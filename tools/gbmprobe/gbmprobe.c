/*
 * gbmprobe: Exp 4 Step 0. Does NVIDIA's GBM backend, and NVIDIA EGL on the GBM
 * platform, work on the guest's virtio-nvgpu `nvidia-drm` device, before any
 * KMS exists there?
 *
 *   gbmprobe /dev/dri/card0 | /dev/dri/renderD128
 *
 * What a GBM compositor does up to the point where it would call
 * drmModeAddFB2 + an atomic commit, then NVGPU_PRESENT instead:
 *   gbm_create_device(fd) -> eglGetPlatformDisplay(GBM) -> GBM window surface
 *   -> draw with GLES2 -> eglSwapBuffers -> gbm_surface_lock_front_buffer
 *   -> NVGPU_PRESENT(bo handle, stride, offset, modifier) on the same fd.
 * Paced by the viewer's present events like the presenter (Exp 2 Step 2):
 * draw on FRAME_DONE, give a bo back to GBM on its RELEASE.
 *
 * Env: W, H (1920x1080), FRAMES (120), FOURCC (XR24 | AR24), MODS (0: plain
 *   gbm_surface_create, as a compositor does without IN_FORMATS; 1: with the
 *   six NVIDIA block-linear modifiers Exp 2 saw), SYNC (wait: CPU-wait on an
 *   EGL fence after the swap; none: present straight after the swap),
 *   CHECK (1: print a CRC per frame in dlp-check's byte order; use AR24),
 *   SEQ0 (first seq number), LOAD (N > 0: instead of the pattern, a
 *   full-frame shader looping N times per pixel that ends in one colour
 *   encoding the frame number, as tools/wlsync
 *   draws; dlp-check SEQ=1 then sees any frame read before the GPU finished).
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

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <gbm.h>
#include <xf86drm.h>
#include <xf86drmMode.h>
#include <drm_fourcc.h>

#include "nvgpu_present.h"
#include "crc32.h"

#define DIE(...) do { fprintf(stderr, "gbmprobe: " __VA_ARGS__); fputc('\n', stderr); exit(1); } while (0)
#define SAY(...) do { printf("gbmprobe: " __VA_ARGS__); putchar('\n'); fflush(stdout); } while (0)
#define MAXBO 8

static long envl(const char *k, long d) { const char *v = getenv(k); return v && *v ? strtol(v, NULL, 0) : d; }
static uint64_t now_ns(void) {
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}
static int has_ext(const char *list, const char *ext) {
	size_t n = strlen(ext);
	for (const char *p = list; p && (p = strstr(p, ext)); p += n)
		if ((p == list || p[-1] == ' ') && (p[n] == ' ' || p[n] == 0)) return 1;
	return 0;
}

struct slot {
	struct gbm_bo *bo;
	int64_t backend_id;
	int busy; /* the viewer holds it */
};
static struct slot slots[MAXBO];
static int nslots;

static struct slot *slot_for(struct gbm_bo *bo) {
	for (int i = 0; i < nslots; i++)
		if (slots[i].bo == bo) return &slots[i];
	if (nslots == MAXBO) DIE("more than %d distinct bos from one surface", MAXBO);
	slots[nslots] = (struct slot){ .bo = bo, .backend_id = -1 };
	return &slots[nslots++];
}

/* A frame: colour from the frame number, a bar stepping 8 px, a binary counter. */
static void draw(uint32_t f, uint32_t w, uint32_t h) {
	glDisable(GL_SCISSOR_TEST);
	glClearColor((float)(f % 64) / 63.0f, 0.25f, 0.5f, 1.0f);
	glClear(GL_COLOR_BUFFER_BIT);
	glEnable(GL_SCISSOR_TEST);
	glScissor((GLint)((f * 8) % w), 0, 32, (GLsizei)h); /* vertical bar: shears under a stride error */
	glClearColor(1, 1, 1, 1);
	glClear(GL_COLOR_BUFFER_BIT);
	for (int b = 0; b < 16; b++) { /* counter cells along the top (GL y is up) */
		glScissor(40 + b * 40, (GLint)h - 60, 32, 32);
		if (f >> b & 1) glClearColor(1, 1, 0, 1); else glClearColor(0, 0, 0, 1);
		glClear(GL_COLOR_BUFFER_BIT);
	}
	glDisable(GL_SCISSOR_TEST);
}

/* LOAD=N: the slow solid-colour frame (see the header). */
static GLuint load_prog;
static GLint load_col;
static GLuint load_shader(GLenum type, const char *src) {
	GLuint sh = glCreateShader(type);
	glShaderSource(sh, 1, &src, NULL);
	glCompileShader(sh);
	GLint ok;
	glGetShaderiv(sh, GL_COMPILE_STATUS, &ok);
	if (!ok) { char log[1024]; glGetShaderInfoLog(sh, sizeof log, NULL, log); fprintf(stderr, "gbmprobe: shader: %s\n", log); exit(1); }
	return sh;
}
static void load_init(int iter) {
	static const char *vs = "attribute vec2 pos;\nvoid main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
	static const char *fsrc =
		"precision highp float;\nuniform vec4 col;\nuniform int iter;\n"
		"void main() {\n  float acc = 0.0;\n"
		"  for (int i = 0; i < 100000; i++) {\n    if (i >= iter) break;\n"
		"    acc = fract(acc * 1.618 + sin(float(i) * 0.37 + gl_FragCoord.x * 0.011 + gl_FragCoord.y * 0.013));\n  }\n"
		"  gl_FragColor = acc > 2.0 ? vec4(1.0, 0.0, 1.0, 1.0) : col;\n}\n";
	static const GLfloat quad[] = { -1, -1, 1, -1, -1, 1, 1, 1 };
	load_prog = glCreateProgram();
	glAttachShader(load_prog, load_shader(GL_VERTEX_SHADER, vs));
	glAttachShader(load_prog, load_shader(GL_FRAGMENT_SHADER, fsrc));
	glBindAttribLocation(load_prog, 0, "pos");
	glLinkProgram(load_prog);
	glUseProgram(load_prog);
	load_col = glGetUniformLocation(load_prog, "col");
	glUniform1i(glGetUniformLocation(load_prog, "iter"), iter);
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, quad);
	glEnableVertexAttribArray(0);
}
static void draw_load(uint32_t f, uint32_t w, uint32_t h) {
	glViewport(0, 0, (GLsizei)w, (GLsizei)h);
	glUniform4f(load_col, (float)(0x20 | (f >> 4 & 15)) / 255.0f, (float)(0x30 | (f >> 8 & 15)) / 255.0f,
		    (float)(0x40 | (f & 15)) / 255.0f, 1.0f);
	glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
}

/* CRC of the back buffer in memory order (top row first, B G R A bytes), what dlp-check prints. */
static uint32_t crc_back(uint32_t w, uint32_t h) {
	static uint8_t *px, *row;
	if (!px) { px = malloc((size_t)w * h * 4); row = malloc((size_t)w * 4); }
	glReadPixels(0, 0, (GLsizei)w, (GLsizei)h, GL_RGBA, GL_UNSIGNED_BYTE, px);
	uint32_t crc = 0;
	for (uint32_t y = 0; y < h; y++) {
		const uint8_t *s = px + (size_t)(h - 1 - y) * w * 4;
		for (uint32_t x = 0; x < w; x++) {
			row[x * 4 + 0] = s[x * 4 + 2];
			row[x * 4 + 1] = s[x * 4 + 1];
			row[x * 4 + 2] = s[x * 4 + 0];
			row[x * 4 + 3] = s[x * 4 + 3];
		}
		crc = dlp_crc32(crc, row, (size_t)w * 4);
	}
	return crc;
}

int main(int argc, char **argv) {
	if (argc != 2) DIE("usage: gbmprobe /dev/dri/cardN|renderDN");
	uint32_t W = (uint32_t)envl("W", 1920), H = (uint32_t)envl("H", 1080);
	long frames = envl("FRAMES", 120), seq0 = envl("SEQ0", 0);
	int use_mods = (int)envl("MODS", 0), check = (int)envl("CHECK", 0);
	const char *fs = getenv("FOURCC"), *sync = getenv("SYNC");
	uint32_t fourcc = fs && !strcmp(fs, "AR24") ? DRM_FORMAT_ARGB8888 : DRM_FORMAT_XRGB8888;
	int do_wait = !(sync && !strcmp(sync, "none"));

	int fd = open(argv[1], O_RDWR | O_CLOEXEC);
	if (fd < 0) DIE("open %s: %s", argv[1], strerror(errno));
	drmVersionPtr v = drmGetVersion(fd);
	SAY("node %s: driver '%s', node type %d, kms %d", argv[1], v ? v->name : "?", drmGetNodeTypeFromFd(fd),
	    drmIsKMS(fd));
	drmFreeVersion(v);

	/* --- GBM --- */
	struct gbm_device *gbm = gbm_create_device(fd);
	if (!gbm) DIE("gbm_create_device failed (errno %s)", strerror(errno));
	SAY("gbm backend '%s'", gbm_device_get_backend_name(gbm));
	SAY("format %.4s supported: scanout|rendering %d, rendering %d", (char *)&fourcc,
	    gbm_device_is_format_supported(gbm, fourcc, GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING),
	    gbm_device_is_format_supported(gbm, fourcc, GBM_BO_USE_RENDERING));
	{ /* a plain scanout bo, as a compositor's cursor or a first probe would make */
		struct gbm_bo *bo = gbm_bo_create(gbm, W, H, fourcc, GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING);
		if (!bo) SAY("gbm_bo_create(scanout|rendering) FAILED: %s", strerror(errno));
		else {
			SAY("gbm_bo_create ok: handle %u stride %u modifier 0x%016llx planes %d", gbm_bo_get_handle(bo).u32,
			    gbm_bo_get_stride(bo), (unsigned long long)gbm_bo_get_modifier(bo), gbm_bo_get_plane_count(bo));
			gbm_bo_destroy(bo);
		}
	}
	static const uint64_t nv_mods[] = { 0x0300000000606010ull, 0x0300000000606011ull, 0x0300000000606012ull,
					    0x0300000000606013ull, 0x0300000000606014ull, 0x0300000000606015ull };
	struct gbm_surface *gs = use_mods
		? gbm_surface_create_with_modifiers2(gbm, W, H, fourcc, nv_mods, 6, GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING)
		: gbm_surface_create(gbm, W, H, fourcc, GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING);
	if (!gs) DIE("gbm_surface_create%s failed: %s", use_mods ? "_with_modifiers2" : "", strerror(errno));
	SAY("gbm surface %ux%u %.4s (%s)", W, H, (char *)&fourcc, use_mods ? "6 modifiers" : "no modifiers");

	/* --- EGL on the GBM platform --- */
	const char *cext = eglQueryString(EGL_NO_DISPLAY, EGL_EXTENSIONS);
	SAY("EGL client extensions: %s", cext ? cext : "(none)");
	PFNEGLGETPLATFORMDISPLAYEXTPROC get_dpy = (void *)eglGetProcAddress("eglGetPlatformDisplayEXT");
	if (!get_dpy || !has_ext(cext, "EGL_KHR_platform_gbm")) DIE("no EGL_KHR_platform_gbm");
	EGLDisplay dpy = get_dpy(EGL_PLATFORM_GBM_KHR, gbm, NULL);
	EGLint maj, min;
	if (dpy == EGL_NO_DISPLAY || !eglInitialize(dpy, &maj, &min)) DIE("EGL on GBM: init failed, 0x%x", eglGetError());
	const char *dext = eglQueryString(dpy, EGL_EXTENSIONS);
	SAY("EGL %d.%d vendor '%s'", maj, min, eglQueryString(dpy, EGL_VENDOR));
	SAY("EGL display extensions: %s", dext);
	static const char *watch[] = { "EGL_ANDROID_native_fence_sync", "EGL_KHR_fence_sync", "EGL_KHR_wait_sync",
				       "EGL_EXT_image_dma_buf_import_modifiers", "EGL_KHR_image_base",
				       "EGL_WL_bind_wayland_display" };
	for (unsigned i = 0; i < sizeof watch / sizeof *watch; i++) SAY("  %s: %s", watch[i], has_ext(dext, watch[i]) ? "yes" : "NO");
	{ /* which DRM device EGL thinks it is on */
		PFNEGLQUERYDISPLAYATTRIBEXTPROC qda = (void *)eglGetProcAddress("eglQueryDisplayAttribEXT");
		PFNEGLQUERYDEVICESTRINGEXTPROC qds = (void *)eglGetProcAddress("eglQueryDeviceStringEXT");
		EGLAttrib d = 0;
		if (qda && qds && qda(dpy, EGL_DEVICE_EXT, &d) && d) {
			const char *card = qds((EGLDeviceEXT)d, EGL_DRM_DEVICE_FILE_EXT);
			const char *rn = qds((EGLDeviceEXT)d, EGL_DRM_RENDER_NODE_FILE_EXT);
			SAY("EGL device: drm file %s, render node %s", card ? card : "(none)", rn ? rn : "(none)");
		} else
			SAY("EGL device: not queryable");
	}
	if (!eglBindAPI(EGL_OPENGL_ES_API)) DIE("eglBindAPI");
	EGLint cfg_attr[] = { EGL_SURFACE_TYPE, EGL_WINDOW_BIT, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_RED_SIZE, 8,
			      EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, fourcc == DRM_FORMAT_ARGB8888 ? 8 : 0,
			      EGL_NONE };
	EGLConfig cfgs[64], cfg = NULL;
	EGLint ncfg = 0;
	eglChooseConfig(dpy, cfg_attr, cfgs, 64, &ncfg);
	for (int i = 0; i < ncfg; i++) { /* the config whose visual is our GBM format */
		EGLint vid = 0;
		eglGetConfigAttrib(dpy, cfgs[i], EGL_NATIVE_VISUAL_ID, &vid);
		if ((uint32_t)vid == fourcc) { cfg = cfgs[i]; break; }
	}
	SAY("EGL configs %d, matching %.4s: %s", ncfg, (char *)&fourcc, cfg ? "yes" : "NO");
	if (!cfg) DIE("no EGL config for the GBM format");
	EGLint ctx_attr[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
	EGLContext ctx = eglCreateContext(dpy, cfg, EGL_NO_CONTEXT, ctx_attr);
	if (ctx == EGL_NO_CONTEXT) DIE("eglCreateContext 0x%x", eglGetError());
	PFNEGLCREATEPLATFORMWINDOWSURFACEEXTPROC mk_surf = (void *)eglGetProcAddress("eglCreatePlatformWindowSurfaceEXT");
	EGLSurface surf = mk_surf ? mk_surf(dpy, cfg, gs, NULL) : eglCreateWindowSurface(dpy, cfg, (EGLNativeWindowType)gs, NULL);
	if (surf == EGL_NO_SURFACE) DIE("EGL window surface on GBM: 0x%x", eglGetError());
	if (!eglMakeCurrent(dpy, surf, surf, ctx)) DIE("eglMakeCurrent 0x%x", eglGetError());
	SAY("GL renderer '%s', version '%s'", glGetString(GL_RENDERER), glGetString(GL_VERSION));
	eglSwapInterval(dpy, 0);
	long load = envl("LOAD", 0);
	if (load > 0) { load_init((int)load); SAY("LOAD %ld: slow solid-colour frames for dlp-check SEQ=1", load); }

	PFNEGLCREATESYNCKHRPROC mk_sync = (void *)eglGetProcAddress("eglCreateSyncKHR");
	PFNEGLCLIENTWAITSYNCKHRPROC wait_sync = (void *)eglGetProcAddress("eglClientWaitSyncKHR");
	PFNEGLDESTROYSYNCKHRPROC del_sync = (void *)eglGetProcAddress("eglDestroySyncKHR");
	if (do_wait && !(mk_sync && wait_sync && has_ext(dext, "EGL_KHR_fence_sync"))) {
		SAY("no EGL_KHR_fence_sync: SYNC=wait falls back to glFinish");
		mk_sync = NULL;
	}

	/* --- frames --- */
	long f = 0, ev_frame = 0, ev_release = 0, ev_presented = 0, ev_gone = 0, stalls = 0, unpaced = 0, exports = 0;
	int want = 1, paced = 0;
	uint64_t t0 = now_ns(), max_present = 0;
	while (f < frames) {
		if (want && gbm_surface_has_free_buffers(gs)) {
			uint64_t ts = now_ns();
			if (load) draw_load((uint32_t)(seq0 + f), W, H);
			else draw((uint32_t)(seq0 + f), W, H);
			uint32_t crc = check ? crc_back(W, H) : 0;
			uint64_t t_sw = now_ns();
			if (!eglSwapBuffers(dpy, surf)) DIE("eglSwapBuffers 0x%x (frame %ld)", eglGetError(), f);
			uint64_t t_sw2 = now_ns();
			if (do_wait) {
				if (mk_sync) {
					EGLSyncKHR s = mk_sync(dpy, EGL_SYNC_FENCE_KHR, NULL);
					wait_sync(dpy, s, EGL_SYNC_FLUSH_COMMANDS_BIT_KHR, 2000000000ull);
					del_sync(dpy, s);
				} else
					glFinish();
			}
			uint64_t t_lk = now_ns();
			struct gbm_bo *bo = gbm_surface_lock_front_buffer(gs);
			if (load && f < 6)
				SAY("frame %ld: draw %.2f ms, eglSwapBuffers %.2f ms, fence wait %.2f ms, lock_front_buffer %.2f ms", f,
				    (double)(t_sw - ts) / 1e6, (double)(t_sw2 - t_sw) / 1e6, (double)(t_lk - t_sw2) / 1e6, (double)(now_ns() - t_lk) / 1e6);
			if (!bo) DIE("gbm_surface_lock_front_buffer failed (frame %ld)", f);
			struct slot *sl = slot_for(bo);
			struct drm_nvgpu_present p = { .handle = gbm_bo_get_handle(bo).u32, .fourcc = gbm_bo_get_format(bo),
				.width = gbm_bo_get_width(bo), .height = gbm_bo_get_height(bo),
				.n_planes = (uint32_t)gbm_bo_get_plane_count(bo), .modifier = gbm_bo_get_modifier(bo),
				.seq = (uint64_t)(seq0 + f), .t_submit_ns = ts, .t_ready_ns = now_ns() };
			if (p.n_planes > NVGPU_PRESENT_MAX_PLANES) DIE("%u planes", p.n_planes);
			for (uint32_t i = 0; i < p.n_planes; i++) {
				p.planes[i].offset = gbm_bo_get_offset(bo, (int)i);
				p.planes[i].stride = gbm_bo_get_stride_for_plane(bo, (int)i);
			}
			if (sl->backend_id < 0)
				SAY("bo %td: handle %u %ux%u %.4s modifier 0x%016llx planes %u offset %u stride %u",
				    sl - slots, p.handle, p.width, p.height, (char *)&p.fourcc, (unsigned long long)p.modifier,
				    p.n_planes, p.planes[0].offset, p.planes[0].stride);
			uint64_t tp = now_ns();
			if (ioctl(fd, DRM_IOCTL_NVGPU_PRESENT, &p)) DIE("NVGPU_PRESENT (frame %ld): %s", f, strerror(errno));
			tp = now_ns() - tp;
			if (tp > max_present) max_present = tp;
			if (p.out_flags & NVGPU_PRESENT_EXPORTED) exports++;
			sl->backend_id = p.buffer_id;
			if (check) printf("gbmprobe: seq %ld buffer %u crc 0x%08x\n", seq0 + f, p.buffer_id, crc);
			f++;
			if (p.out_flags & NVGPU_PRESENT_VIEWER) {
				paced = 1;
				sl->busy = 1;
				want = 0;
			} else { /* nobody watching: give the bo straight back, pace at 60 */
				unpaced++;
				gbm_surface_release_buffer(gs, bo);
				struct timespec d = { 0, 16666667 };
				nanosleep(&d, NULL);
			}
			continue;
		}
		struct pollfd pfd = { .fd = fd, .events = POLLIN };
		int pr = poll(&pfd, 1, 1000);
		if (pr < 0 && errno == EINTR) continue;
		if (pr <= 0) { /* a lost event costs a second, not a hang */
			stalls++;
			for (int i = 0; i < nslots; i++)
				if (slots[i].busy) { slots[i].busy = 0; gbm_surface_release_buffer(gs, slots[i].bo); }
			want = 1;
			continue;
		}
		char evbuf[4096];
		ssize_t n = read(fd, evbuf, sizeof evbuf);
		for (ssize_t off = 0; n > 0 && off + (ssize_t)sizeof(struct nvgpu_drm_event) <= n;) {
			struct drm_nvgpu_event_present *e = (void *)(evbuf + off);
			if (e->base.length < sizeof e->base) break;
			if (e->base.type == DRM_NVGPU_EVENT_PRESENT && e->base.length >= sizeof *e) {
				if (e->flags & NVGPU_EV_VIEWER_GONE) ev_gone++;
				if (e->kind == NVGPU_EV_FRAME_DONE) { ev_frame++; want = 1; }
				else if (e->kind == NVGPU_EV_PRESENTED) ev_presented++;
				else if (e->kind == NVGPU_EV_RELEASE) {
					ev_release++;
					for (int i = 0; i < nslots; i++)
						if (slots[i].busy && slots[i].backend_id == (int64_t)e->buffer_id) {
							slots[i].busy = 0;
							gbm_surface_release_buffer(gs, slots[i].bo);
						}
				}
			}
			off += e->base.length;
		}
	}
	double secs = (double)(now_ns() - t0) / 1e9;
	SAY("RESULT %ld frames in %.2f s = %.1f fps, %d distinct bos, %ld exports, %s; events frame_done %ld "
	    "release %ld presented %ld viewer_gone %ld; stalls %ld unpaced %ld; NVGPU_PRESENT max %.3f ms",
	    frames, secs, frames / secs, nslots, exports, paced ? "paced by the viewer" : "unpaced", ev_frame,
	    ev_release, ev_presented, ev_gone, stalls, unpaced, max_present / 1e6);
	eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglDestroySurface(dpy, surf);
	eglTerminate(dpy);
	gbm_surface_destroy(gs);
	gbm_device_destroy(gbm);
	close(fd);
	return 0;
}
