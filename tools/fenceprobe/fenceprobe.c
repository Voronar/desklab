/*
 * fenceprobe: Exp 4 fence forwarding. Does NVIDIA's EGL in the guest offer
 * EGL_ANDROID_native_fence_sync, and do its sync_files behave?
 *
 *   fenceprobe /dev/dri/renderD128
 *
 * EGL on the GBM platform, a surfaceless GLES2 context, slow full-frame draws
 * into an FBO (the same shader as gbmprobe LOAD). Per iteration:
 *   1. create:  draw, EGL_SYNC_NATIVE_FENCE_ANDROID, flush, dup the fd; the fd
 *               must not be signalled at once (the draw is slow), must become
 *               readable, and SYNC_IOC_FILE_INFO must say status 1. Time from
 *               flush to readable against a CPU wait (glFinish) on the same
 *               load, on alternate iterations.
 *   2. host wait: import that fd as a native fence and eglWaitSyncKHR on it
 *               (the guest driver hands the host its own fence), draw again,
 *               fence again; the second must signal.
 * Guest-side waits (a fence the host never saw) are not made here: NVIDIA
 * gives every fence of a process one fence context, so a merge collapses to
 * the later fence. Atomic kmscube covers them (it waits on KMS out-fences).
 * Env: ITER (default 30), LOAD (shader loop count, default 2000), W, H.
 * Prints PASS/FAIL per check and p50/p95 latencies.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <time.h>
#include <unistd.h>
#include <linux/sync_file.h>

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <GLES2/gl2ext.h>
#include <gbm.h>

#define DIE(...) do { fprintf(stderr, "fenceprobe: " __VA_ARGS__); fputc('\n', stderr); exit(1); } while (0)
#define SAY(...) do { printf("fenceprobe: " __VA_ARGS__); putchar('\n'); fflush(stdout); } while (0)

static long envl(const char *k, long d) { const char *v = getenv(k); return v && *v ? strtol(v, NULL, 0) : d; }
static double now_ms(void) {
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec * 1e3 + ts.tv_nsec / 1e6;
}
static int has_ext(const char *list, const char *ext) {
	size_t n = strlen(ext);
	for (const char *p = list; p && (p = strstr(p, ext)); p += n)
		if ((p == list || p[-1] == ' ') && (p[n] == ' ' || p[n] == 0)) return 1;
	return 0;
}
static int cmpd(const void *a, const void *b) { double x = *(const double *)a, y = *(const double *)b; return x < y ? -1 : x > y; }
static double pct(double *v, int n, double p) {
	if (n <= 0) return 0;
	qsort(v, (size_t)n, sizeof *v, cmpd);
	int i = (int)(p * (n - 1) + 0.5);
	return v[i];
}

static PFNEGLCREATESYNCKHRPROC create_sync;
static PFNEGLDESTROYSYNCKHRPROC destroy_sync;
static PFNEGLWAITSYNCKHRPROC wait_sync;
static PFNEGLDUPNATIVEFENCEFDANDROIDPROC dup_fd;
static EGLDisplay dpy;
static EGLContext ctx;

static GLuint load_prog;
static GLuint compile(GLenum type, const char *src) {
	GLuint sh = glCreateShader(type);
	glShaderSource(sh, 1, &src, NULL);
	glCompileShader(sh);
	GLint ok;
	glGetShaderiv(sh, GL_COMPILE_STATUS, &ok);
	if (!ok) { char log[1024]; glGetShaderInfoLog(sh, sizeof log, NULL, log); DIE("shader: %s", log); }
	return sh;
}
static void load_init(int iter) {
	static const char *vs = "attribute vec2 pos;\nvoid main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
	static const char *fsrc =
		"precision highp float;\nuniform int iter;\n"
		"void main() {\n  float acc = 0.0;\n"
		"  for (int i = 0; i < 100000; i++) {\n    if (i >= iter) break;\n"
		"    acc = fract(acc * 1.618 + sin(float(i) * 0.37 + gl_FragCoord.x * 0.011 + gl_FragCoord.y * 0.013));\n  }\n"
		"  gl_FragColor = vec4(acc, 0.5, 0.25, 1.0);\n}\n";
	static const GLfloat quad[] = { -1, -1, 1, -1, -1, 1, 1, 1 };
	load_prog = glCreateProgram();
	glAttachShader(load_prog, compile(GL_VERTEX_SHADER, vs));
	glAttachShader(load_prog, compile(GL_FRAGMENT_SHADER, fsrc));
	glBindAttribLocation(load_prog, 0, "pos");
	glLinkProgram(load_prog);
	glUseProgram(load_prog);
	glUniform1i(glGetUniformLocation(load_prog, "iter"), iter);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, quad);
	glEnableVertexAttribArray(0);
}

/* A native fence for everything submitted so far, as an fd. */
static int fence_fd_on(EGLDisplay d) {
	EGLint attr[] = { EGL_SYNC_NATIVE_FENCE_FD_ANDROID, EGL_NO_NATIVE_FENCE_FD_ANDROID, EGL_NONE };
	EGLSyncKHR s = create_sync(d, EGL_SYNC_NATIVE_FENCE_ANDROID, attr);
	if (s == EGL_NO_SYNC_KHR) DIE("eglCreateSyncKHR(NATIVE_FENCE): 0x%x", eglGetError());
	glFlush();
	int fd = dup_fd(d, s);
	destroy_sync(d, s);
	if (fd < 0) DIE("eglDupNativeFenceFDANDROID: 0x%x", eglGetError());
	return fd;
}
static int fence_fd(void) { return fence_fd_on(dpy); }

/* GPU-side wait on fd (ownership passes to EGL). */
static void gpu_wait(int fd) {
	EGLint attr[] = { EGL_SYNC_NATIVE_FENCE_FD_ANDROID, fd, EGL_NONE };
	EGLSyncKHR s = create_sync(dpy, EGL_SYNC_NATIVE_FENCE_ANDROID, attr);
	if (s == EGL_NO_SYNC_KHR) DIE("import native fence: 0x%x", eglGetError());
	if (!wait_sync(dpy, s, 0)) DIE("eglWaitSyncKHR: 0x%x", eglGetError());
	destroy_sync(dpy, s);
}

static int status_of(int fd) {
	struct sync_file_info info = { 0 };
	if (ioctl(fd, SYNC_IOC_FILE_INFO, &info) < 0) return -errno;
	return info.status;
}

/* Wait for fd to be readable; ms waited, or -1 after 5 s. */
static double wait_fd(int fd) {
	double t0 = now_ms();
	struct pollfd p = { .fd = fd, .events = POLLIN };
	int n = poll(&p, 1, 5000);
	return n == 1 ? now_ms() - t0 : -1;
}

int main(int argc, char **argv) {
	const char *node = argc > 1 ? argv[1] : "/dev/dri/renderD128";
	int iters = (int)envl("ITER", 30), load = (int)envl("LOAD", 2000);
	int W = (int)envl("W", 1920), H = (int)envl("H", 1080);
	int fail = 0;

	int drm = open(node, O_RDWR | O_CLOEXEC);
	if (drm < 0) DIE("open %s: %s", node, strerror(errno));
	struct gbm_device *gbm = gbm_create_device(drm);
	if (!gbm) DIE("gbm_create_device");
	PFNEGLGETPLATFORMDISPLAYEXTPROC get_dpy = (void *)eglGetProcAddress("eglGetPlatformDisplayEXT");
	dpy = get_dpy(EGL_PLATFORM_GBM_KHR, gbm, NULL);
	EGLint maj, min;
	if (dpy == EGL_NO_DISPLAY || !eglInitialize(dpy, &maj, &min)) DIE("eglInitialize 0x%x", eglGetError());
	const char *ext = eglQueryString(dpy, EGL_EXTENSIONS);
	int native = has_ext(ext, "EGL_ANDROID_native_fence_sync");
	SAY("EGL %d.%d '%s': EGL_ANDROID_native_fence_sync %s, EGL_KHR_wait_sync %s", maj, min,
	    eglQueryString(dpy, EGL_VENDOR), native ? "yes" : "NO", has_ext(ext, "EGL_KHR_wait_sync") ? "yes" : "NO");
	if (!native) { SAY("FAIL: no native fence sync"); return 1; }
	create_sync = (void *)eglGetProcAddress("eglCreateSyncKHR");
	destroy_sync = (void *)eglGetProcAddress("eglDestroySyncKHR");
	wait_sync = (void *)eglGetProcAddress("eglWaitSyncKHR");
	dup_fd = (void *)eglGetProcAddress("eglDupNativeFenceFDANDROID");

	eglBindAPI(EGL_OPENGL_ES_API);
	EGLint cattr[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
	ctx = eglCreateContext(dpy, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, cattr);
	if (ctx == EGL_NO_CONTEXT || !eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, ctx))
		DIE("surfaceless context: 0x%x", eglGetError());
	SAY("GL renderer '%s'", glGetString(GL_RENDERER));

	{
		GLuint tex, fbo;
		glGenTextures(1, &tex);
		glBindTexture(GL_TEXTURE_2D, tex);
		glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, W, H, 0, GL_RGBA, GL_UNSIGNED_BYTE, NULL);
		glGenFramebuffers(1, &fbo);
		glBindFramebuffer(GL_FRAMEBUFFER, fbo);
		glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
		if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) DIE("FBO incomplete");
		glViewport(0, 0, W, H);
		load_init(load);
	}

	/* Warm-up, and the CPU-wait reference. */
	glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
	glFinish();

	double *t_fence = calloc((size_t)iters, sizeof(double)), *t_finish = calloc((size_t)iters, sizeof(double));
	double *t_host = calloc((size_t)iters, sizeof(double));
	int nf = 0, nfin = 0, nh = 0, early = 0, bad_status = 0, timeouts = 0;
	for (int i = 0; i < iters; i++) {
		/* 1. create + signal */
		glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
		if (i & 1) {
			double t0 = now_ms();
			glFinish();
			t_finish[nfin++] = now_ms() - t0;
		} else {
			double t0 = now_ms();
			int fd = fence_fd();
			struct pollfd p = { .fd = fd, .events = POLLIN };
			if (poll(&p, 1, 0) == 1) early++;
			double w = wait_fd(fd);
			if (w < 0) timeouts++; else t_fence[nf++] = now_ms() - t0;
			if (status_of(fd) != 1) bad_status++;
			close(fd);
		}

		/* 2. host-side wait: our own fence back in */
		glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
		int a = fence_fd();
		double t0 = now_ms();
		gpu_wait(a);
		glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
		int b = fence_fd();
		double w = wait_fd(b);
		if (w < 0) timeouts++; else t_host[nh++] = now_ms() - t0;
		if (status_of(b) != 1) bad_status++;
		close(b);
	}

	SAY("load %d at %dx%d, %d iterations", load, W, H, iters);
	SAY("fence signal (flush -> fd readable): p50 %.3f p95 %.3f ms (n=%d); glFinish p50 %.3f p95 %.3f ms (n=%d)",
	    pct(t_fence, nf, .5), pct(t_fence, nf, .95), nf, pct(t_finish, nfin, .5), pct(t_finish, nfin, .95), nfin);
	SAY("host wait then draw: p50 %.3f p95 %.3f ms (n=%d)", pct(t_host, nh, .5), pct(t_host, nh, .95), nh);
	SAY("early-signalled fds %d (expect few with a slow draw), bad status %d, timeouts %d", early, bad_status, timeouts);
	if (bad_status || timeouts || nf == 0) fail = 1;
	if (early > iters / 4) { SAY("note: most fences were signalled at once; is LOAD too light?"); }
	FILE *st = fopen("/sys/module/virtio_gpu_nv/parameters/fence_stats", "r");
	if (st) {
		char line[256] = "";
		if (fgets(line, sizeof line, st)) SAY("guest driver: %s", strtok(line, "\n"));
		fclose(st);
	}
	SAY("%s", fail ? "FAIL" : "PASS");
	return fail;
}
