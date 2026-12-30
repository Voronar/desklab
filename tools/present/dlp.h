/*
 * dlp: the desklab present protocol, between a frame producer and the viewer.
 *
 * Producer: the Step 0 host presenter, and later the virtio-nvgpu backend on
 * behalf of a guest. Viewer: viewer/ (Rust, a Wayland client).
 *
 * Transport: AF_UNIX SOCK_SEQPACKET, one message per packet, little-endian,
 * fixed layouts. The producer listens (the backend already binds its socket
 * before entering its sandbox), and the viewer connects. Dma-buf fds travel as
 * SCM_RIGHTS on DLP_IMPORT, one per plane.
 *
 * viewer/src/proto.rs and device/src/present.rs (patches/virtio-nvgpu) mirror this file. Change
 * them together. docs/frame-protocol.md explains it and says when the version rises.
 */
#ifndef DLP_H
#define DLP_H
#include <stdint.h>

#define DLP_VERSION 1
#define DLP_MAX_PLANES 4
#define DLP_MAX_FORMATS 512

enum dlp_type {
	/* viewer -> producer */
	DLP_HELLO = 1,       /* format/modifier pairs the compositor takes */
	DLP_FRAME_DONE = 2,  /* the compositor wants a new frame (frame callback) */
	DLP_RELEASE = 3,     /* the buffer is free to render into again */
	DLP_PRESENTED = 4,   /* presentation feedback for one frame */
	DLP_OUTPUT = 5,      /* the output's refresh: after HELLO, and on a change */
	DLP_GLANCE = 6,      /* instead of HELLO, just a header: IMPORT and PRESENT of the
	                      * frame shown now, if any, then the producer hangs up. It
	                      * doesn't disturb the viewer. */
	/* producer -> viewer */
	DLP_IMPORT = 0x81,   /* a new buffer, with its fds */
	DLP_PRESENT = 0x82,  /* show this buffer */
	DLP_DESTROY = 0x83,  /* forget this buffer */
	DLP_CURSOR = 0x84,   /* the guest's pointer moved or changed */
};

struct dlp_hdr {
	uint32_t type;
	uint32_t size; /* whole message, header included */
};

struct dlp_format {
	uint32_t fourcc;
	uint32_t pad;
	uint64_t modifier;
};

struct dlp_hello {
	struct dlp_hdr hdr;
	uint32_t version;
	uint32_t n_formats; /* entries that follow, at most DLP_MAX_FORMATS */
	struct dlp_format formats[];
};

struct dlp_frame_done {
	struct dlp_hdr hdr;
	uint64_t t_ns; /* viewer CLOCK_MONOTONIC when the callback fired */
};

struct dlp_release {
	struct dlp_hdr hdr;
	uint32_t buffer_id;
	uint32_t pad;
};

/* flags: wp_presentation_feedback.kind, plus DLP_DISCARDED / DLP_REPLACED */
#define DLP_PRESENTED_VSYNC 0x1
#define DLP_PRESENTED_HW_CLOCK 0x2
#define DLP_PRESENTED_HW_COMPLETION 0x4
#define DLP_PRESENTED_ZERO_COPY 0x8
#define DLP_DISCARDED 0x100 /* the compositor never showed it */
#define DLP_REPLACED 0x200  /* a newer frame arrived before it was committed */

struct dlp_presented {
	struct dlp_hdr hdr;
	uint64_t seq;
	uint64_t t_ns;      /* presentation time, CLOCK_MONOTONIC; 0 if discarded */
	uint32_t refresh_ns;
	uint32_t flags;
};

struct dlp_output {
	struct dlp_hdr hdr;
	uint32_t refresh_ns;
	uint32_t pad;
};

struct dlp_plane {
	uint32_t offset;
	uint32_t stride;
};

struct dlp_import {
	struct dlp_hdr hdr;
	uint32_t buffer_id;
	uint32_t fourcc;
	uint32_t width;
	uint32_t height;
	uint32_t n_planes; /* SCM_RIGHTS carries exactly this many fds */
	uint32_t pad;
	uint64_t modifier;
	struct dlp_plane planes[DLP_MAX_PLANES];
};

struct dlp_present {
	struct dlp_hdr hdr;
	uint32_t buffer_id;
	uint32_t pad;
	uint64_t seq;
	uint64_t t_submit_ns; /* producer clock; the host's own in Step 0 */
	uint64_t t_ready_ns;  /* when the render fence signalled */
};

/* The guest's pointer. With DLP_CURSOR_IMAGE its image is new: width * height
 * premultiplied ARGB8888 pixels follow. x, y: where the image's top left corner is
 * on the guest's screen. */
struct dlp_cursor {
	struct dlp_hdr hdr;
	uint32_t flags;
	uint32_t width;
	uint32_t height;
	int32_t x;
	int32_t y;
	uint32_t screen_width;
	uint32_t screen_height;
	uint32_t pad;
	uint32_t pixels[];
};
#define DLP_CURSOR_VISIBLE 0x1
#define DLP_CURSOR_IMAGE 0x2

struct dlp_destroy {
	struct dlp_hdr hdr;
	uint32_t buffer_id;
	uint32_t pad;
};

#endif
