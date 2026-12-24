/* desklab Exp 4: Wayland EGL client for checking compositor/client sync.
 *
 * A maximized xdg toplevel. Each frame runs a deliberately slow fragment
 * shader over the whole window and ends with one solid color that encodes
 * the frame counter: B = 0x40 | bits 0-3, R = 0x20 | bits 4-7, G = 0x30 | bits
 * 8-11, a dark blue whose changes the eye doesn't notice. If the
 * compositor samples a buffer before the GPU has finished it, the composited
 * frame shows a half-drawn window (mixed colors) or the buffer's previous
 * contents (the counter goes back). tools/present/dlp-check SEQ=1 checks for
 * both on every frame the guest scans out.
 *
 * Env: ITER (shader loop count per pixel, default 400), SECS (default 10),
 *      FULL=1 (fullscreen instead of maximized), INTERVAL (swap interval, 1),
 *      GAP_MS (sleep between frames: sporadic updates, like typing; default 0).
 * With wp_presentation, it also reports commit->presented (the compositor's
 * presentation feedback) per frame: p50/p95/max at the end. */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wayland-client.h>
#include <wayland-egl.h>
#include "xdg-shell-client-protocol.h"
#include "presentation-time-client-protocol.h"

#define DIE(...) do { fprintf(stderr, "wlsync: " __VA_ARGS__); fputc('\n', stderr); exit(1); } while (0)

static struct wl_compositor *comp;
static struct xdg_wm_base *wm;
static struct wp_presentation *pres;
static clockid_t pres_clock = CLOCK_MONOTONIC;
#define MAXF 100000
static double lat[MAXF];
static unsigned n_lat, n_discarded;
static int width, height, configured, closed;

static void reg_global(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t ver) {
	(void)d;
	if (!strcmp(iface, wl_compositor_interface.name))
		comp = wl_registry_bind(r, name, &wl_compositor_interface, 4);
	else if (!strcmp(iface, xdg_wm_base_interface.name))
		wm = wl_registry_bind(r, name, &xdg_wm_base_interface, 1);
	else if (!strcmp(iface, wp_presentation_interface.name))
		pres = wl_registry_bind(r, name, &wp_presentation_interface, 1);
	(void)ver;
}
static void reg_remove(void *d, struct wl_registry *r, uint32_t n) { (void)d; (void)r; (void)n; }
static const struct wl_registry_listener reg_l = { reg_global, reg_remove };

static void wm_ping(void *d, struct xdg_wm_base *w, uint32_t serial) { (void)d; xdg_wm_base_pong(w, serial); }
static const struct xdg_wm_base_listener wm_l = { wm_ping };

static void xs_configure(void *d, struct xdg_surface *xs, uint32_t serial) {
	(void)d;
	xdg_surface_ack_configure(xs, serial);
	configured = 1;
}
static const struct xdg_surface_listener xs_l = { xs_configure };

static void tl_configure(void *d, struct xdg_toplevel *t, int32_t w, int32_t h, struct wl_array *st) {
	(void)d; (void)t; (void)st;
	if (w > 0 && h > 0) { width = w; height = h; }
}
static void tl_close(void *d, struct xdg_toplevel *t) { (void)d; (void)t; closed = 1; }
static const struct xdg_toplevel_listener tl_l = { tl_configure, tl_close };

static void p_clock(void *d, struct wp_presentation *p, uint32_t clk) { (void)d; (void)p; pres_clock = clk; }
static const struct wp_presentation_listener pres_l = { p_clock };
static void fb_sync(void *d, struct wp_presentation_feedback *f, struct wl_output *o) { (void)d; (void)f; (void)o; }
static void fb_presented(void *d, struct wp_presentation_feedback *f, uint32_t hi, uint32_t lo, uint32_t ns,
			 uint32_t refresh, uint32_t shi, uint32_t slo, uint32_t flags) {
	(void)refresh; (void)shi; (void)slo; (void)flags;
	double t = (double)(((uint64_t)hi << 32) | lo) + ns / 1e9;
	double *commit = d;
	if (n_lat < MAXF) lat[n_lat++] = (t - *commit) * 1e3;
	free(commit);
	wp_presentation_feedback_destroy(f);
}
static void fb_discarded(void *d, struct wp_presentation_feedback *f) { free(d); n_discarded++; wp_presentation_feedback_destroy(f); }
static const struct wp_presentation_feedback_listener fb_l = { fb_sync, fb_presented, fb_discarded };
static int cmpd(const void *a, const void *b) { double x = *(const double *)a, y = *(const double *)b; return x < y ? -1 : x > y; }

static const char *vs_src =
	"attribute vec2 pos;\n"
	"void main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
static const char *fs_src =
	"precision highp float;\n"
	"uniform vec4 col;\n"
	"uniform int iter;\n"
	"void main() {\n"
	"  float acc = 0.0;\n"
	"  for (int i = 0; i < 100000; i++) {\n"
	"    if (i >= iter) break;\n"
	"    acc = fract(acc * 1.618 + sin(float(i) * 0.37 + gl_FragCoord.x * 0.011 + gl_FragCoord.y * 0.013));\n"
	"  }\n"
	"  gl_FragColor = acc > 2.0 ? vec4(1.0, 0.0, 1.0, 1.0) : col;\n"
	"}\n";

static GLuint shader(GLenum type, const char *src) {
	GLuint s = glCreateShader(type);
	glShaderSource(s, 1, &src, NULL);
	glCompileShader(s);
	GLint ok;
	glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
	if (!ok) {
		char log[1024];
		glGetShaderInfoLog(s, sizeof log, NULL, log);
		DIE("shader: %s", log);
	}
	return s;
}

static double now(void) {
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

int main(void) {
	int iter = getenv("ITER") ? atoi(getenv("ITER")) : 400;
	double secs = getenv("SECS") ? atof(getenv("SECS")) : 10;
	int interval = getenv("INTERVAL") ? atoi(getenv("INTERVAL")) : 1;

	struct wl_display *dpy = wl_display_connect(NULL);
	if (!dpy) DIE("no Wayland display");
	struct wl_registry *reg = wl_display_get_registry(dpy);
	wl_registry_add_listener(reg, &reg_l, NULL);
	wl_display_roundtrip(dpy);
	if (!comp || !wm) DIE("compositor lacks wl_compositor or xdg_wm_base");
	xdg_wm_base_add_listener(wm, &wm_l, NULL);
	if (pres) wp_presentation_add_listener(pres, &pres_l, NULL);
	wl_display_roundtrip(dpy);
	int gap_ms = getenv("GAP_MS") ? atoi(getenv("GAP_MS")) : 0;

	struct wl_surface *surf = wl_compositor_create_surface(comp);
	struct xdg_surface *xs = xdg_wm_base_get_xdg_surface(wm, surf);
	xdg_surface_add_listener(xs, &xs_l, NULL);
	struct xdg_toplevel *tl = xdg_surface_get_toplevel(xs);
	xdg_toplevel_add_listener(tl, &tl_l, NULL);
	xdg_toplevel_set_title(tl, "wlsync");
	if (getenv("FULL") && atoi(getenv("FULL"))) xdg_toplevel_set_fullscreen(tl, NULL);
	else xdg_toplevel_set_maximized(tl);
	wl_surface_commit(surf);
	while (!configured) if (wl_display_dispatch(dpy) < 0) DIE("dispatch failed");
	if (!width) { width = 1280; height = 720; }

	EGLDisplay ed = eglGetPlatformDisplay(EGL_PLATFORM_WAYLAND_KHR, dpy, NULL);
	EGLint maj, min;
	if (!eglInitialize(ed, &maj, &min)) DIE("eglInitialize failed");
	printf("wlsync: EGL %d.%d vendor '%s'\n", maj, min, eglQueryString(ed, EGL_VENDOR));
	const char *ext = eglQueryString(ed, EGL_EXTENSIONS);
	printf("wlsync: native_fence_sync %s\n", strstr(ext, "EGL_ANDROID_native_fence_sync") ? "yes" : "NO");
	eglBindAPI(EGL_OPENGL_ES_API);
	EGLint ca[] = { EGL_SURFACE_TYPE, EGL_WINDOW_BIT, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT,
			EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 0, EGL_NONE };
	EGLConfig cfg;
	EGLint n;
	if (!eglChooseConfig(ed, ca, &cfg, 1, &n) || n < 1) DIE("no EGL config");
	EGLint xa[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
	EGLContext ctx = eglCreateContext(ed, cfg, EGL_NO_CONTEXT, xa);
	struct wl_egl_window *ew = wl_egl_window_create(surf, width, height);
	EGLSurface es = eglCreateWindowSurface(ed, cfg, (EGLNativeWindowType)ew, NULL);
	if (ctx == EGL_NO_CONTEXT || es == EGL_NO_SURFACE) DIE("EGL context/surface failed: 0x%x", eglGetError());
	eglMakeCurrent(ed, es, es, ctx);
	eglSwapInterval(ed, interval);
	printf("wlsync: %dx%d, ITER %d, GL '%s'\n", width, height, iter, glGetString(GL_RENDERER));

	GLuint prog = glCreateProgram();
	glAttachShader(prog, shader(GL_VERTEX_SHADER, vs_src));
	glAttachShader(prog, shader(GL_FRAGMENT_SHADER, fs_src));
	glBindAttribLocation(prog, 0, "pos");
	glLinkProgram(prog);
	glUseProgram(prog);
	GLint u_col = glGetUniformLocation(prog, "col"), u_iter = glGetUniformLocation(prog, "iter");
	static const GLfloat quad[] = { -1, -1, 1, -1, -1, 1, 1, 1 };
	glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, quad);
	glEnableVertexAttribArray(0);
	glUniform1i(u_iter, iter);

	double t0 = now(), tl_print = t0;
	unsigned frame = 0, last = 0;
	double swap_sum = 0, swap_max = 0;
	int bw = width, bh = height;
	while (!closed && now() - t0 < secs) {
		wl_display_dispatch_pending(dpy);
		/* A tiling compositor sends its real size after the first configure; without the
		 * resize the viewport covers only part of the buffer and the rest is never drawn. */
		if (bw != width || bh != height)
			wl_egl_window_resize(ew, bw = width, bh = height, 0, 0);
		frame++;
		glViewport(0, 0, width, height);
		glUniform4f(u_col, (float)(0x20 | (frame >> 4 & 15)) / 255.0f, (float)(0x30 | (frame >> 8 & 15)) / 255.0f,
			    (float)(0x40 | (frame & 15)) / 255.0f, 1.0f);
		glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
		double ts = now();
		struct wp_presentation_feedback *fb = pres ? wp_presentation_feedback(pres, surf) : NULL;
		if (!eglSwapBuffers(ed, es)) DIE("eglSwapBuffers: 0x%x", eglGetError());
		if (fb) {
			/* eglSwapBuffers commits as it returns (it CPU-waits rendering first) */
			struct timespec tc; clock_gettime(pres_clock, &tc);
			double *c = malloc(sizeof *c); *c = (double)tc.tv_sec + tc.tv_nsec / 1e9;
			wp_presentation_feedback_add_listener(fb, &fb_l, c);
		}
		ts = now() - ts;
		if (gap_ms) {
			struct timespec g = { gap_ms / 1000, (gap_ms % 1000) * 1000000L };
			nanosleep(&g, NULL);
			wl_display_roundtrip(dpy);
		}
		swap_sum += ts;
		if (ts > swap_max) swap_max = ts;
		if (now() - tl_print >= 2) {
			printf("wlsync: %.1f fps\n", (frame - last) / (now() - tl_print));
			tl_print = now();
			last = frame;
		}
	}
	wl_display_roundtrip(dpy);
	if (n_lat) {
		qsort(lat, n_lat, sizeof lat[0], cmpd);
		printf("wlsync: commit->presented (guest compositor) p50 %.1f p95 %.1f max %.1f ms over %u frames, %u discarded%s\n",
		       lat[n_lat / 2], lat[n_lat * 95 / 100], lat[n_lat - 1], n_lat, n_discarded,
		       gap_ms ? " (sporadic)" : "");
	}
	printf("wlsync: RESULT %u frames in %.1f s = %.1f fps (ITER %d), eglSwapBuffers avg %.2f ms max %.2f ms\n",
	       frame, now() - t0, frame / (now() - t0), iter, frame ? swap_sum / frame * 1e3 : 0, swap_max * 1e3);
	return 0;
}
