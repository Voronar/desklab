/*
 * dlp-check: a dlp viewer that checks pixels instead of showing them.
 *
 *   dlp-check SOCKET [FRAMES]
 *   dlp-check SOCKET glance FILE    the frame shown now, as a PPM; a viewer can stay open
 *
 * Connects to a producer (the host presenter, or the virtio-nvgpu backend on a
 * guest's behalf), offers the modifiers this GPU can import, imports every
 * IMPORTed dma-buf into Vulkan with the producer's explicit plane layout, and
 * on each PRESENT copies the image to a buffer and prints the CRC-32 of its
 * tight BGRA rows -- the same CRC the producer prints with CHECK=1. Then it
 * releases the buffer and asks for the next frame, as the viewer would.
 *
 * A match across the VM boundary means the host dma-buf the backend exported
 * holds exactly the guest's pixels, and that the descriptor (modifier, offset,
 * stride) describes them correctly.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include <vulkan/vulkan.h>
#include <drm_fourcc.h>

#include "dlp.h"
#include "crc32.h"
#include <signal.h>

#define VK(x) do { VkResult r_ = (x); if (r_ != VK_SUCCESS) { \
	fprintf(stderr, "dlp-check: %s failed: %d (line %d)\n", #x, r_, __LINE__); exit(1); } } while (0)
#define DIE(...) do { fprintf(stderr, "dlp-check: " __VA_ARGS__); fputc('\n', stderr); exit(1); } while (0)
#define MAXBUF 64

static VkPhysicalDevice pd;
static VkDevice dev;
static VkQueue queue;
static uint32_t qfam;
static VkCommandPool pool;
static VkCommandBuffer cmd;
static VkFence fence;

struct ibuf {
	int live;
	VkImage img;
	VkDeviceMemory mem;
	uint32_t w, h;
	int rgba; /* AB24/XB24: R G B A in memory; else B G R A */
};
static struct ibuf bufs[MAXBUF];

static void vk_init(void) {
	VkApplicationInfo app = { .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
		.pApplicationName = "desklab-dlp-check", .apiVersion = VK_API_VERSION_1_3 };
	VkInstanceCreateInfo ici = { .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app };
	VkInstance inst;
	VK(vkCreateInstance(&ici, NULL, &inst));
	uint32_t n = 8;
	VkPhysicalDevice pds[8];
	VK(vkEnumeratePhysicalDevices(inst, &n, pds));
	for (uint32_t i = 0; i < n && !pd; i++) {
		VkPhysicalDeviceProperties p;
		vkGetPhysicalDeviceProperties(pds[i], &p);
		if (p.vendorID == 0x10de) pd = pds[i];
	}
	if (!pd) DIE("no NVIDIA device");
	uint32_t nq = 8;
	VkQueueFamilyProperties qp[8];
	vkGetPhysicalDeviceQueueFamilyProperties(pd, &nq, qp);
	for (qfam = 0; qfam < nq && !(qp[qfam].queueFlags & VK_QUEUE_TRANSFER_BIT) &&
		       !(qp[qfam].queueFlags & VK_QUEUE_GRAPHICS_BIT); qfam++)
		;
	static const char *exts[] = {
		VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME,
		VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME,
		VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME,
		VK_EXT_QUEUE_FAMILY_FOREIGN_EXTENSION_NAME,
	};
	float prio = 1.0f;
	VkDeviceQueueCreateInfo qci = { .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
		.queueFamilyIndex = qfam, .queueCount = 1, .pQueuePriorities = &prio };
	VkDeviceCreateInfo dci = { .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1,
		.pQueueCreateInfos = &qci, .enabledExtensionCount = 4, .ppEnabledExtensionNames = exts };
	VK(vkCreateDevice(pd, &dci, NULL, &dev));
	vkGetDeviceQueue(dev, qfam, 0, &queue);
	VkCommandPoolCreateInfo cpci = { .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
		.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex = qfam };
	VK(vkCreateCommandPool(dev, &cpci, NULL, &pool));
	VkCommandBufferAllocateInfo cbai = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
		.commandPool = pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
	VK(vkAllocateCommandBuffers(dev, &cbai, &cmd));
	VkFenceCreateInfo fci = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
	VK(vkCreateFence(dev, &fci, NULL, &fence));
}

static uint32_t find_mem(uint32_t bits, VkMemoryPropertyFlags want) {
	VkPhysicalDeviceMemoryProperties mp;
	vkGetPhysicalDeviceMemoryProperties(pd, &mp);
	for (uint32_t i = 0; i < mp.memoryTypeCount; i++)
		if ((bits & (1u << i)) && (mp.memoryTypes[i].propertyFlags & want) == want) return i;
	return UINT32_MAX;
}

/* Modifiers this device can import XRGB8888 with and copy from. */
static int import_mods(struct dlp_format *out, int max) {
	VkDrmFormatModifierPropertiesListEXT l = { .sType = VK_STRUCTURE_TYPE_DRM_FORMAT_MODIFIER_PROPERTIES_LIST_EXT };
	VkFormatProperties2 fp = { .sType = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2, .pNext = &l };
	vkGetPhysicalDeviceFormatProperties2(pd, VK_FORMAT_B8G8R8A8_UNORM, &fp);
	VkDrmFormatModifierPropertiesEXT *p = calloc(l.drmFormatModifierCount, sizeof *p);
	l.pDrmFormatModifierProperties = p;
	vkGetPhysicalDeviceFormatProperties2(pd, VK_FORMAT_B8G8R8A8_UNORM, &fp);
	int n = 0;
	for (uint32_t i = 0; i < l.drmFormatModifierCount && n < max; i++) {
		if (p[i].drmFormatModifierPlaneCount != 1 ||
		    !(p[i].drmFormatModifierTilingFeatures & VK_FORMAT_FEATURE_TRANSFER_SRC_BIT))
			continue;
		out[n].fourcc = DRM_FORMAT_XRGB8888;
		out[n].pad = 0;
		out[n].modifier = p[i].drmFormatModifier;
		n++;
	}
	free(p);
	return n;
}

static void import(const struct dlp_import *im, int fd) {
	if (im->buffer_id >= MAXBUF) DIE("buffer id %u out of range", im->buffer_id);
	int rgba = im->fourcc == DRM_FORMAT_ABGR8888 || im->fourcc == DRM_FORMAT_XBGR8888;
	if (im->fourcc != DRM_FORMAT_XRGB8888 && im->fourcc != DRM_FORMAT_ARGB8888 && !rgba)
		DIE("buffer %u: fourcc %.4s not handled", im->buffer_id, (const char *)&im->fourcc);
	VkFormat vkfmt = rgba ? VK_FORMAT_R8G8B8A8_UNORM : VK_FORMAT_B8G8R8A8_UNORM;
	struct ibuf *b = &bufs[im->buffer_id];
	if (b->live) {
		vkDestroyImage(dev, b->img, NULL);
		vkFreeMemory(dev, b->mem, NULL);
	}
	VkSubresourceLayout pl = { .offset = im->planes[0].offset, .rowPitch = im->planes[0].stride };
	VkImageDrmFormatModifierExplicitCreateInfoEXT ex = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_EXPLICIT_CREATE_INFO_EXT,
		.drmFormatModifier = im->modifier, .drmFormatModifierPlaneCount = 1, .pPlaneLayouts = &pl };
	VkExternalMemoryImageCreateInfo emi = { .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
		.pNext = &ex, .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT };
	VkImageCreateInfo ici = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .pNext = &emi,
		.imageType = VK_IMAGE_TYPE_2D, .format = vkfmt, .extent = { im->width, im->height, 1 },
		.mipLevels = 1, .arrayLayers = 1, .samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT, .usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
		.sharingMode = VK_SHARING_MODE_EXCLUSIVE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED };
	VK(vkCreateImage(dev, &ici, NULL, &b->img));

	VkMemoryRequirements mr;
	vkGetImageMemoryRequirements(dev, b->img, &mr);
	PFN_vkGetMemoryFdPropertiesKHR fdprops = (void *)vkGetDeviceProcAddr(dev, "vkGetMemoryFdPropertiesKHR");
	VkMemoryFdPropertiesKHR fpr = { .sType = VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR };
	VK(fdprops(dev, VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, fd, &fpr));
	uint32_t mt = find_mem(mr.memoryTypeBits & fpr.memoryTypeBits, 0);
	if (mt == UINT32_MAX) DIE("buffer %u: no memory type for the import (image 0x%x, fd 0x%x)", im->buffer_id,
				  mr.memoryTypeBits, fpr.memoryTypeBits);
	off_t size = lseek(fd, 0, SEEK_END);
	VkMemoryDedicatedAllocateInfo ded = { .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO, .image = b->img };
	VkImportMemoryFdInfoKHR imp = { .sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR, .pNext = &ded,
		.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, .fd = fd };
	VkMemoryAllocateInfo mai = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = &imp,
		.allocationSize = mr.size, .memoryTypeIndex = mt };
	VK(vkAllocateMemory(dev, &mai, NULL, &b->mem)); /* the fd now belongs to the driver */
	VK(vkBindImageMemory(dev, b->img, b->mem, 0));
	b->w = im->width;
	b->rgba = rgba;
	b->h = im->height;
	b->live = 1;
	printf("dlp-check: import buffer %u %ux%u modifier 0x%016llx offset %u stride %u, dma-buf %lld bytes, "
	       "image needs %llu\n", im->buffer_id, im->width, im->height, (unsigned long long)im->modifier,
	       im->planes[0].offset, im->planes[0].stride, (long long)size, (unsigned long long)mr.size);
}

/* DUMP=dir: every DUMP_EVERY-th frame (default 120) also goes to dir/seq-N.ppm. */
static const void *last_map;
static const char *glance;
static void dump_ppm(const struct ibuf *b, unsigned long long seq) {
	const char *dir = getenv("DUMP");
	char path[512];
	if (glance) snprintf(path, sizeof path, "%s", glance);
	else snprintf(path, sizeof path, "%s/seq-%06llu.ppm", dir, seq);
	FILE *f = fopen(path, "wb");
	if (!f) { fprintf(stderr, "dlp-check: %s: %s\n", path, strerror(errno)); return; }
	fprintf(f, "P6\n%u %u\n255\n", b->w, b->h);
	const uint8_t *px = last_map;
	for (size_t i = 0; i < (size_t)b->w * b->h; i++) { /* B G R A in memory */
		uint8_t rgb[3] = { px[i * 4 + (b->rgba ? 0 : 2)], px[i * 4 + 1], px[i * 4 + (b->rgba ? 2 : 0)] };
		fwrite(rgb, 1, 3, f);
	}
	fclose(f);
	printf("dlp-check: dumped %s\n", path);
}

/* SEQ=1: the frame shows a tools/wlsync window filled with one color that
 * encodes its frame counter (12 bits: B = 0x4., R = 0x2., G = 0x3., lowest first). Sample a grid in the
 * middle of the output: every sample must be the same frame (else the
 * compositor read a half-drawn buffer), and the counter must never go back
 * (else it read a buffer the client had not finished re-rendering). */
static struct { long frames, foreign, mixed, regress, repeat, advance; int have; unsigned last; } sq;
static void seq_check(const struct ibuf *b, unsigned long long seq) {
	const uint8_t *px = last_map;
	unsigned v0 = 0, nmark = 0, nother = 0, differ = 0;
	for (int gy = 0; gy < 8; gy++)
		for (int gx = 0; gx < 8; gx++) {
			size_t x = (size_t)b->w * (35 + gx * 30 / 7) / 100, y = (size_t)b->h * (35 + gy * 30 / 7) / 100;
			const uint8_t *p = px + (y * b->w + x) * 4;
			unsigned r = p[b->rgba ? 0 : 2], g = p[1], bl = p[b->rgba ? 2 : 0];
			if (bl >> 4 != 4 || r >> 4 != 2 || g >> 4 != 3) { nother++; continue; }
			unsigned v = (bl & 15) | (r & 15) << 4 | (g & 15) << 8;
			if (!nmark++) v0 = v;
			else if (v != v0) differ++;
		}
	sq.frames++;
	if (!nmark) { sq.foreign++; return; }
	if (nother || differ) {
		if (sq.mixed++ < 5) {
			printf("dlp-check: SEQ mixed frame at seq %llu: %u marked, %u other, %u differ from 0x%04x\n",
			       seq, nmark, nother, differ, v0);
			if (getenv("DUMP")) dump_ppm(b, seq);
		}
		return;
	}
	if (sq.have) {
		int d = (int)((v0 - sq.last + 2048) & 4095) - 2048;
		if (d < 0) {
			if (sq.regress++ < 5) {
				printf("dlp-check: SEQ regression at seq %llu: 0x%04x after 0x%04x\n", seq, v0, sq.last);
				if (getenv("DUMP")) dump_ppm(b, seq);
			}
		} else if (d == 0) sq.repeat++;
		else sq.advance++;
	}
	sq.have = 1;
	sq.last = v0;
}

static uint32_t check(struct ibuf *b) {
	static VkBuffer rb;
	static VkDeviceMemory rm;
	static void *map;
	static VkDeviceSize cap;
	VkDeviceSize need = (VkDeviceSize)b->w * b->h * 4;
	if (need > cap) {
		if (rb) { vkDestroyBuffer(dev, rb, NULL); vkFreeMemory(dev, rm, NULL); }
		VkBufferCreateInfo bci = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = need,
			.usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT };
		VK(vkCreateBuffer(dev, &bci, NULL, &rb));
		VkMemoryRequirements mr;
		vkGetBufferMemoryRequirements(dev, rb, &mr);
		/* Cached first: write-combined memory is very slow for the CPU to read. */
		uint32_t mt = find_mem(mr.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_CACHED_BIT);
		if (mt == UINT32_MAX)
			mt = find_mem(mr.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
		VkMemoryAllocateInfo mai = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = mr.size,
			.memoryTypeIndex = mt };
		VK(vkAllocateMemory(dev, &mai, NULL, &rm));
		VK(vkBindBufferMemory(dev, rb, rm, 0));
		VK(vkMapMemory(dev, rm, 0, VK_WHOLE_SIZE, 0, &map));
		cap = need;
	}
	VK(vkResetCommandBuffer(cmd, 0));
	VkCommandBufferBeginInfo bi = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
		.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
	VK(vkBeginCommandBuffer(cmd, &bi));
	/* Acquire from the producer, keeping the contents: oldLayout GENERAL, not UNDEFINED. */
	VkImageMemoryBarrier acq = { .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
		.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT, .oldLayout = VK_IMAGE_LAYOUT_GENERAL,
		.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, .srcQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT,
		.dstQueueFamilyIndex = qfam, .image = b->img, .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
	vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL,
			     1, &acq);
	VkBufferImageCopy region = { .imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 },
		.imageExtent = { b->w, b->h, 1 } };
	vkCmdCopyImageToBuffer(cmd, b->img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, rb, 1, &region);
	VkImageMemoryBarrier rel = acq;
	rel.srcAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
	rel.dstAccessMask = 0;
	rel.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
	rel.newLayout = VK_IMAGE_LAYOUT_GENERAL;
	rel.srcQueueFamilyIndex = qfam;
	rel.dstQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT;
	VkBufferMemoryBarrier hb = { .sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
		.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
		.buffer = rb, .size = VK_WHOLE_SIZE };
	vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT | VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
			     0, 0, NULL, 1, &hb, 1, &rel);
	VK(vkEndCommandBuffer(cmd));
	VkSubmitInfo si = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd };
	VK(vkResetFences(dev, 1, &fence));
	VK(vkQueueSubmit(queue, 1, &si, fence));
	VK(vkWaitForFences(dev, 1, &fence, VK_TRUE, 2000000000ull));
	VkMappedMemoryRange mrg = { .sType = VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE, .memory = rm, .size = VK_WHOLE_SIZE };
	VK(vkInvalidateMappedMemoryRanges(dev, 1, &mrg));
	last_map = map;
	return dlp_crc32(0, map, (size_t)need);
}

/* SIGINT (the run scripts send it when QEMU exits) ends the loop, so the
 * summary still prints. */
static volatile sig_atomic_t stop;
static void on_int(int sig) { (void)sig; stop = 1; }

static void send_msg(int s, const void *m, size_t len) {
	if (send(s, m, len, MSG_NOSIGNAL) != (ssize_t)len) DIE("send: %s", strerror(errno));
}

int main(int argc, char **argv) {
	if (argc < 2) DIE("usage: dlp-check SOCKET [FRAMES | glance FILE]");
	if (argc == 4 && !strcmp(argv[2], "glance")) glance = argv[3];
	long frames = argc > 2 ? strtol(argv[2], NULL, 0) : 0; /* 0: until the producer hangs up */
	vk_init();

	int s = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
	struct sockaddr_un sa = { .sun_family = AF_UNIX };
	snprintf(sa.sun_path, sizeof sa.sun_path, "%s", argv[1]);
	if (s < 0 || connect(s, (void *)&sa, sizeof sa)) DIE("connect %s: %s", argv[1], strerror(errno));

	if (glance) {
		struct dlp_hdr g = { DLP_GLANCE, sizeof g };
		send_msg(s, &g, sizeof g);
		goto receive;
	}
	static union { struct dlp_hello h; char raw[sizeof(struct dlp_hello) + 64 * sizeof(struct dlp_format)]; } hm;
	int n = import_mods(hm.h.formats, 64);
	hm.h.hdr.type = DLP_HELLO;
	hm.h.hdr.size = (uint32_t)(sizeof hm.h + (size_t)n * sizeof(struct dlp_format));
	hm.h.version = DLP_VERSION;
	hm.h.n_formats = (uint32_t)n;
	send_msg(s, &hm, hm.h.hdr.size);
	printf("dlp-check: offered %d modifiers\n", n);

	struct sigaction sa_int = { .sa_handler = on_int }; /* no SA_RESTART: recvmsg returns EINTR */
	sigaction(SIGINT, &sa_int, NULL);
	long seen;
receive:
	seen = 0;
	for (;;) {
		union { struct dlp_hdr h; struct dlp_import i; struct dlp_present p; struct dlp_destroy d; char raw[256]; } m;
		char cbuf[CMSG_SPACE(sizeof(int) * DLP_MAX_PLANES)];
		struct iovec iov = { .iov_base = &m, .iov_len = sizeof m };
		struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = cbuf, .msg_controllen = sizeof cbuf };
		ssize_t r = recvmsg(s, &mh, MSG_CMSG_CLOEXEC);
		if (r == 0) break;
		if (r < 0) {
			if (errno == ECONNRESET || (errno == EINTR && stop)) break;
			DIE("recv: %s", strerror(errno));
		}
		int fds[DLP_MAX_PLANES], nfds = 0;
		for (struct cmsghdr *c = CMSG_FIRSTHDR(&mh); c; c = CMSG_NXTHDR(&mh, c))
			if (c->cmsg_level == SOL_SOCKET && c->cmsg_type == SCM_RIGHTS) {
				nfds = (int)((c->cmsg_len - CMSG_LEN(0)) / sizeof(int));
				memcpy(fds, CMSG_DATA(c), sizeof(int) * (size_t)nfds);
			}
		switch (m.h.type) {
		case DLP_IMPORT:
			if (nfds != 1 || m.i.n_planes != 1) DIE("IMPORT: %d fds, %u planes (1 expected)", nfds, m.i.n_planes);
			if (glance) m.i.buffer_id = 0; /* a long session's ids pass MAXBUF */
			import(&m.i, fds[0]);
			break;
		case DLP_PRESENT: {
			if (glance) m.p.buffer_id = 0;
			if (m.p.buffer_id >= MAXBUF || !bufs[m.p.buffer_id].live) DIE("PRESENT of unknown buffer %u", m.p.buffer_id);
			uint32_t crc = check(&bufs[m.p.buffer_id]);
			if (glance) { dump_ppm(&bufs[m.p.buffer_id], 0); close(s); return 0; }
			printf("dlp-check: seq %llu buffer %u crc 0x%08x\n", (unsigned long long)m.p.seq, m.p.buffer_id, crc);
			if (getenv("SEQ")) seq_check(&bufs[m.p.buffer_id], (unsigned long long)m.p.seq);
			if (getenv("CENTRE")) { /* colours across the output's middle, for the tab check (cli/checks.py) */
				const struct ibuf *cb = &bufs[m.p.buffer_id];
				struct timespec ct;
				clock_gettime(CLOCK_MONOTONIC, &ct);
				printf("dlp-check: centre seq %llu rgb", (unsigned long long)m.p.seq);
				/* Three points: one may be under the pointer, or outside a tiled window. */
				for (int i = 1; i <= 3; i++) {
					const uint8_t *cp = (const uint8_t *)last_map + ((size_t)cb->h / 2 * cb->w + (size_t)cb->w * i / 4) * 4;
					printf(" %02x%02x%02x", cp[cb->rgba ? 0 : 2], cp[1], cp[cb->rgba ? 2 : 0]);
				}
				printf(" t %.1f\n", ct.tv_sec * 1e3 + ct.tv_nsec / 1e6);
			}
			{
				static long every = -1, n_seen;
				if (every < 0) every = getenv("DUMP_EVERY") ? strtol(getenv("DUMP_EVERY"), NULL, 0) : 120;
				if (getenv("DUMP") && every > 0 && n_seen++ % every == every - 1)
					dump_ppm(&bufs[m.p.buffer_id], (unsigned long long)m.p.seq);
			}
			fflush(stdout);
			struct dlp_release rl = { { DLP_RELEASE, sizeof rl }, m.p.buffer_id, 0 };
			send_msg(s, &rl, sizeof rl);
			struct timespec t;
			clock_gettime(CLOCK_MONOTONIC, &t);
			struct dlp_frame_done fd = { { DLP_FRAME_DONE, sizeof fd },
				(uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec };
			send_msg(s, &fd, sizeof fd);
			if (frames && ++seen >= frames) goto out;
			break;
		}
		case DLP_DESTROY:
			if (m.d.buffer_id < MAXBUF && bufs[m.d.buffer_id].live) {
				vkDestroyImage(dev, bufs[m.d.buffer_id].img, NULL);
				vkFreeMemory(dev, bufs[m.d.buffer_id].mem, NULL);
				bufs[m.d.buffer_id].live = 0;
			}
			break;
		default:
			for (int i = 0; i < nfds; i++) close(fds[i]);
		}
	}
	if (glance) DIE("the guest shows nothing");
out:
	if (getenv("SEQ"))
		printf("dlp-check: SEQ %s: %ld frames, %ld without the window, %ld advanced, %ld repeated, %ld went back, %ld mixed\n",
		       sq.regress || sq.mixed ? "FAIL" : "PASS", sq.frames, sq.foreign, sq.advance, sq.repeat, sq.regress, sq.mixed);
	close(s);
	return 0;
}
