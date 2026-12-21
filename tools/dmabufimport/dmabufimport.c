/*
 * dmabufimport: can a Wayland compositor in the guest import client dma-bufs?
 * (Exp 4, COSMIC: cosmic-comp logs "Failed to render texture ... import for
 * wrong devices" for some client buffers, and those windows flicker.)
 *
 *   dmabufimport [/dev/dri/renderD128]
 *
 * For every modifier NVIDIA EGL advertises for AB24 and AR24 (what a compositor
 * offers clients in its linux-dmabuf feedback), and each size in SIZES:
 *   1. the producer allocates a GBM bo with that modifier, clears it to a
 *      colour through GL, glFinish, exports the dma-buf;
 *   2. "same":  the producer imports its own fd as an EGLImage and reads it back;
 *   3. "other": a second process (own fd, own EGL display, as a compositor)
 *      imports the fd and reads it back;
 *   4. "freed": as 3, but the producer destroys its bo and closes its fd first,
 *      as a client does after wl_buffer.destroy while the compositor still
 *      holds the buffer.
 * The importer samples the image the way a compositor does: EGLImage ->
 * GL_TEXTURE_2D -> FBO -> glReadPixels of one pixel.
 *
 * Env: SIZES (default 144x28,664x600,1920x1080), FOURCCS (AB24,AR24).
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <GLES2/gl2ext.h>
#include <drm_fourcc.h>
#include <gbm.h>

#define SAY(...) do { printf(__VA_ARGS__); fflush(stdout); } while (0)

struct gl {
	int fd;
	struct gbm_device *gbm;
	EGLDisplay dpy;
	EGLContext ctx;
	PFNEGLCREATEIMAGEKHRPROC create_image;
	PFNEGLDESTROYIMAGEKHRPROC destroy_image;
	PFNGLEGLIMAGETARGETTEXTURE2DOESPROC image_target;
	PFNEGLQUERYDMABUFMODIFIERSEXTPROC query_mods;
};

struct desc {
	uint32_t fourcc, w, h, stride, offset;
	uint64_t modifier;
	uint32_t free_first;
	uint32_t rgba; /* colour the producer cleared to, as read back by GL */
};

static int gl_init(struct gl *g, const char *node)
{
	g->fd = open(node, O_RDWR | O_CLOEXEC);
	if (g->fd < 0) { perror(node); return -1; }
	g->gbm = gbm_create_device(g->fd);
	if (!g->gbm) { SAY("gbm_create_device failed\n"); return -1; }
	PFNEGLGETPLATFORMDISPLAYEXTPROC gpd = (void *)eglGetProcAddress("eglGetPlatformDisplayEXT");
	g->dpy = gpd(EGL_PLATFORM_GBM_KHR, g->gbm, NULL);
	if (!eglInitialize(g->dpy, NULL, NULL)) { SAY("eglInitialize: %#x\n", eglGetError()); return -1; }
	eglBindAPI(EGL_OPENGL_ES_API);
	const EGLint ca[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
	g->ctx = eglCreateContext(g->dpy, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, ca);
	if (!g->ctx || !eglMakeCurrent(g->dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, g->ctx)) {
		SAY("context: %#x\n", eglGetError()); return -1;
	}
	g->create_image = (void *)eglGetProcAddress("eglCreateImageKHR");
	g->destroy_image = (void *)eglGetProcAddress("eglDestroyImageKHR");
	g->image_target = (void *)eglGetProcAddress("glEGLImageTargetTexture2DOES");
	g->query_mods = (void *)eglGetProcAddress("eglQueryDmaBufModifiersEXT");
	return 0;
}

static EGLImageKHR import(struct gl *g, int fd, const struct desc *d, EGLint *err)
{
	const EGLint a[] = {
		EGL_WIDTH, (EGLint)d->w, EGL_HEIGHT, (EGLint)d->h,
		EGL_LINUX_DRM_FOURCC_EXT, (EGLint)d->fourcc,
		EGL_DMA_BUF_PLANE0_FD_EXT, fd,
		EGL_DMA_BUF_PLANE0_OFFSET_EXT, (EGLint)d->offset,
		EGL_DMA_BUF_PLANE0_PITCH_EXT, (EGLint)d->stride,
		EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, (EGLint)(d->modifier & 0xffffffff),
		EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, (EGLint)(d->modifier >> 32),
		EGL_NONE,
	};
	EGLImageKHR img = g->create_image(g->dpy, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT, NULL, a);
	*err = img ? EGL_SUCCESS : eglGetError();
	return img;
}

/* EGLImage -> texture -> FBO; clear it (rgba != 0) or read one pixel back. */
static const char *touch(struct gl *g, EGLImageKHR img, uint32_t clear, uint32_t *px)
{
	static char why[64];
	GLuint tex, fbo;
	glGenTextures(1, &tex);
	glBindTexture(GL_TEXTURE_2D, tex);
	g->image_target(GL_TEXTURE_2D, img);
	GLenum e = glGetError();
	if (e) { snprintf(why, sizeof why, "image->texture gl %#x", e); return why; }
	glGenFramebuffers(1, &fbo);
	glBindFramebuffer(GL_FRAMEBUFFER, fbo);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
	GLenum st = glCheckFramebufferStatus(GL_FRAMEBUFFER);
	if (st != GL_FRAMEBUFFER_COMPLETE) { snprintf(why, sizeof why, "fbo %#x", st); return why; }
	if (clear) {
		glClearColor((clear & 0xff) / 255.f, ((clear >> 8) & 0xff) / 255.f,
			     ((clear >> 16) & 0xff) / 255.f, 1.f);
		glClear(GL_COLOR_BUFFER_BIT);
	} else {
		*px = 0;
		glReadPixels(1, 1, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px);
	}
	glFinish();
	e = glGetError();
	glDeleteFramebuffers(1, &fbo);
	glDeleteTextures(1, &tex);
	if (e) { snprintf(why, sizeof why, "draw/read gl %#x", e); return why; }
	return NULL;
}

/* ---- the second process: a compositor importing a client's buffer ---- */

static int send_fd(int s, int fd, const void *buf, size_t n)
{
	char c[CMSG_SPACE(sizeof(int))] = { 0 };
	struct iovec iov = { (void *)buf, n };
	struct msghdr m = { .msg_iov = &iov, .msg_iovlen = 1 };
	if (fd >= 0) {
		m.msg_control = c; m.msg_controllen = sizeof c;
		struct cmsghdr *h = CMSG_FIRSTHDR(&m);
		h->cmsg_level = SOL_SOCKET; h->cmsg_type = SCM_RIGHTS; h->cmsg_len = CMSG_LEN(sizeof(int));
		memcpy(CMSG_DATA(h), &fd, sizeof(int));
	}
	return sendmsg(s, &m, 0) == (ssize_t)n ? 0 : -1;
}

static ssize_t recv_fd(int s, int *fd, void *buf, size_t n)
{
	char c[CMSG_SPACE(sizeof(int))];
	struct iovec iov = { buf, n };
	struct msghdr m = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = c, .msg_controllen = sizeof c };
	ssize_t r = recvmsg(s, &m, MSG_CMSG_CLOEXEC);
	*fd = -1;
	struct cmsghdr *h = CMSG_FIRSTHDR(&m);
	if (r > 0 && h && h->cmsg_type == SCM_RIGHTS) memcpy(fd, CMSG_DATA(h), sizeof(int));
	return r;
}

static void importer(int s, const char *node)
{
	struct gl g;
	char res[128];
	if (gl_init(&g, node)) _exit(1);
	for (;;) {
		struct desc d; int fd; char go;
		if (recv_fd(s, &fd, &d, sizeof d) != sizeof d) _exit(0);
		if (read(s, &go, 1) != 1) _exit(0); /* the producer has freed its side, if asked */
		EGLint err; uint32_t px = 0;
		EGLImageKHR img = import(&g, fd, &d, &err);
		if (!img) snprintf(res, sizeof res, "FAIL eglCreateImage %#x", err);
		else {
			const char *why = touch(&g, img, 0, &px);
			if (why) snprintf(res, sizeof res, "FAIL %s", why);
			else if (px != d.rgba) snprintf(res, sizeof res, "WRONG %08x want %08x", px, d.rgba);
			else snprintf(res, sizeof res, "ok");
			g.destroy_image(g.dpy, img);
		}
		close(fd);
		if (write(s, res, sizeof res) != sizeof res) _exit(1);
	}
}

static const char *ask(int s, int fd, const struct desc *d, struct gbm_bo **bo, int *own_fd)
{
	static char res[128];
	if (send_fd(s, fd, d, sizeof *d)) return "send failed";
	if (d->free_first) {
		gbm_bo_destroy(*bo); *bo = NULL;
		close(*own_fd); *own_fd = -1;
	}
	if (write(s, "g", 1) != 1 || read(s, res, sizeof res) != sizeof res) return "importer died";
	return res;
}

int main(int argc, char **argv)
{
	const char *node = argc > 1 ? argv[1] : "/dev/dri/renderD128";
	const char *sizes = getenv("SIZES") ? getenv("SIZES") : "144x28,664x600,1920x1080";
	const char *fccs = getenv("FOURCCS") ? getenv("FOURCCS") : "AB24,AR24";
	int sv[2];
	if (socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, sv)) { perror("socketpair"); return 1; }
	pid_t pid = fork(); /* before any EGL in this process */
	if (pid == 0) { close(sv[0]); importer(sv[1], node); _exit(0); }
	close(sv[1]);

	struct gl g;
	if (gl_init(&g, node)) return 1;
	int fails = 0, n_tests = 0;
	for (const char *f = fccs; *f; f += (f[4] == ',') ? 5 : 4) {
		uint32_t fourcc = fourcc_code(f[0], f[1], f[2], f[3]);
		uint64_t mods[64]; EGLBoolean ext[64]; EGLint nm = 0;
		g.query_mods(g.dpy, (EGLint)fourcc, 64, mods, ext, &nm);
		SAY("%.4s: EGL advertises %d modifiers\n", f, nm);
		for (int i = 0; i < nm; i++) {
			for (const char *sz = sizes; sz && *sz; ) {
				unsigned w, h;
				if (sscanf(sz, "%ux%u", &w, &h) != 2) break;
				const char *next = strchr(sz, ',');
				sz = next ? next + 1 : NULL;
				SAY("  %.4s %#018llx%s %4ux%-4u ", f, (unsigned long long)mods[i], ext[i] ? " ext" : "    ", w, h);
				struct gbm_bo *bo = gbm_bo_create_with_modifiers2(g.gbm, w, h, fourcc, &mods[i], 1,
										  GBM_BO_USE_RENDERING);
				if (!bo) { SAY("alloc FAIL (%s)\n", strerror(errno)); continue; }
				struct desc d = { fourcc, w, h, gbm_bo_get_stride_for_plane(bo, 0),
						  gbm_bo_get_offset(bo, 0), gbm_bo_get_modifier(bo), 0, 0 };
				int fd = gbm_bo_get_fd_for_plane(bo, 0);
				/* the colour, then what GL reads back for it (byte order per fourcc) */
				uint32_t colour = 0x00a05030 + (uint32_t)(i * 7 + w) % 64;
				EGLint err; uint32_t px = 0;
				EGLImageKHR img = import(&g, fd, &d, &err);
				const char *why = img ? touch(&g, img, colour, NULL) : "eglCreateImage";
				if (why) { SAY("producer FAIL %s %#x\n", why, err); fails++; gbm_bo_destroy(bo); close(fd); continue; }
				why = touch(&g, img, 0, &px);
				g.destroy_image(g.dpy, img);
				d.rgba = px;
				SAY("stride %u | same %s", d.stride, why ? why : "ok");
				n_tests += 3;
				fails += !!why;
				const char *r = ask(sv[0], fd, &d, &bo, &fd);
				SAY(" | other %s", r);
				fails += strcmp(r, "ok") != 0;
				/* again, with the producer's bo and fds gone before the import */
				close(fd); fd = -1;
				int fd2 = gbm_bo_get_fd_for_plane(bo, 0);
				d.free_first = 1;
				r = ask(sv[0], fd2, &d, &bo, &fd2);
				SAY(" | freed %s\n", r);
				fails += strcmp(r, "ok") != 0;
				if (bo) gbm_bo_destroy(bo);
				if (fd >= 0) close(fd);
				if (fd2 >= 0) close(fd2);
			}
		}
	}
	close(sv[0]);
	waitpid(pid, NULL, 0);
	SAY("dmabufimport: %d of %d imports failed\n", fails, n_tests);
	return fails != 0;
}
