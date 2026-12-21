/*
 * nofence.so: LD_PRELOAD shim for A/B runs (Exp 4 fence forwarding). Hides
 * supports_sync_fd/supports_semsurf from NVIDIA's GET_DEV_INFO, so one process
 * runs as it did before fences were forwarded while the rest of the guest
 * session keeps them.
 *   LD_PRELOAD=/path/nofence.so firefox ...
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdarg.h>
#include <stdint.h>
#include <sys/ioctl.h>

/* DRM_IOWR(0x43, struct drm_nvidia_get_dev_info_params), 9 x u32 */
#define NV_GET_DEV_INFO 0xC0246443UL

int ioctl(int fd, unsigned long req, ...) {
	static int (*real)(int, unsigned long, ...);
	va_list ap;
	va_start(ap, req);
	void *arg = va_arg(ap, void *);
	va_end(ap);
	if (!real) real = (int (*)(int, unsigned long, ...))dlsym(RTLD_NEXT, "ioctl");
	int r = real(fd, req, arg);
	if (r == 0 && req == NV_GET_DEV_INFO && arg) {
		uint32_t *p = arg;
		p[7] = 0; /* supports_sync_fd */
		p[8] = 0; /* supports_semsurf */
	}
	return r;
}
