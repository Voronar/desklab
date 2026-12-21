/*
 * Userspace view of the virtio-nvgpu desklab present ioctl. Mirrors struct
 * drm_nvgpu_present / DRM_IOCTL_NVGPU_PRESENT in driver/virtio_gpu_nv.c.
 */
#ifndef NVGPU_PRESENT_H
#define NVGPU_PRESENT_H
#include <stdint.h>
#include <sys/ioctl.h>

#define NVGPU_PRESENT_MAX_PLANES 4

struct drm_nvgpu_present {
	uint32_t handle; /* guest GEM handle on the virtio-nvgpu render node */
	uint32_t fourcc;
	uint32_t width;
	uint32_t height;
	uint32_t n_planes;
	uint32_t flags;
	uint64_t modifier;
	struct {
		uint32_t offset;
		uint32_t stride;
	} planes[NVGPU_PRESENT_MAX_PLANES];
	uint64_t seq;
	uint64_t t_submit_ns;
	uint64_t t_ready_ns;
	uint32_t buffer_id; /* out: the backend's id for the host object */
	uint32_t out_flags; /* out: bit 0 = exported by this call */
};
_Static_assert(sizeof(struct drm_nvgpu_present) == 96, "drm_nvgpu_present layout");

#define DRM_IOCTL_NVGPU_PRESENT _IOWR('d', 0x70, struct drm_nvgpu_present)
/* out_flags */
#define NVGPU_PRESENT_EXPORTED 0x1
#define NVGPU_PRESENT_VIEWER 0x2 /* a viewer is connected: events will follow */

/*
 * Step 2: what read() on the render node returns after a present, one per
 * viewer message (struct drm_nvgpu_event_present in the driver).
 */
#define DRM_NVGPU_EVENT_PRESENT 0x80000070
#define NVGPU_EV_FRAME_DONE 1 /* the viewer wants a frame */
#define NVGPU_EV_RELEASE 2    /* buffer_id may be rendered into again */
#define NVGPU_EV_PRESENTED 3  /* frame seq shown at t_host_ns (flags: dlp.h) */
#define NVGPU_EV_VIEWER_GONE 0x1000
struct nvgpu_drm_event {
	uint32_t type;
	uint32_t length;
};
struct drm_nvgpu_event_present {
	struct nvgpu_drm_event base;
	uint32_t kind;
	uint32_t buffer_id;
	uint64_t seq;
	uint64_t t_host_ns; /* host CLOCK_MONOTONIC */
	uint32_t refresh_ns;
	uint32_t flags;
};
_Static_assert(sizeof(struct drm_nvgpu_event_present) == 40, "drm_nvgpu_event_present layout");

/* Core DRM, without pulling in libdrm's headers. */
struct nvgpu_prime_handle {
	uint32_t handle;
	uint32_t flags;
	int32_t fd;
};
#define NVGPU_IOCTL_PRIME_FD_TO_HANDLE _IOWR('d', 0x2e, struct nvgpu_prime_handle)
#endif
