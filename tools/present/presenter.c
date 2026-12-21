/*
 * presenter: Exp 2 Step 0 producer. Renders into exportable dma-buf images on
 * the host GPU and hands them to the viewer over the dlp protocol (dlp.h).
 *
 *   presenter SOCKET            (host: listens on SOCKET, serves one viewer)
 *   presenter /dev/dri/renderDN (guest: presents through the virtio-nvgpu
 *                                render node's NVGPU_PRESENT ioctl; the backend
 *                                exports the host buffer to the viewer)
 *
 * Env (defaults): W=1920 H=1080 FRAMES=600 BUFFERS=3 INSTANCES=1
 *   MODIFIER=auto|linear|0x...   pick from the viewer's list, or force one
 *   FPS=0                        0 = render on each frame callback, else pace
 *   SEQ0=0                       first sequence number (keeps runs apart in logs)
 *   CHECK=0                      1 = read each frame back and print its CRC-32
 *                                    (tight BGRA rows), to compare with dlp-check
 *
 * Sync v1: the CPU waits for the render fence before sending PRESENT, which
 * is what the guest will do through the backend.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include <vulkan/vulkan.h>
#include <drm_fourcc.h>

#include "dlp.h"
#include "crc32.h"
#include "nvgpu_present.h"
#include <fcntl.h>
#include "present_vert.h"
#include "present_frag.h"

#define VK(x) do { VkResult r_ = (x); if (r_ != VK_SUCCESS) { \
	fprintf(stderr, "presenter: %s failed: %d (line %d)\n", #x, r_, __LINE__); exit(1); } } while (0)
#define DIE(...) do { fprintf(stderr, "presenter: " __VA_ARGS__); fputc('\n', stderr); exit(1); } while (0)
#define MAXBUF 8

static uint64_t now_ns(void) {
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

static long envl(const char *k, long d) {
	const char *v = getenv(k);
	return v && *v ? strtol(v, NULL, 0) : d;
}

/* ---- socket ---- */

static int sock_send(int s, const void *msg, size_t len, const int *fds, int nfds) {
	struct iovec iov = { .iov_base = (void *)msg, .iov_len = len };
	char cbuf[CMSG_SPACE(sizeof(int) * DLP_MAX_PLANES)];
	struct msghdr m = { .msg_iov = &iov, .msg_iovlen = 1 };
	if (nfds) {
		memset(cbuf, 0, sizeof cbuf);
		m.msg_control = cbuf;
		m.msg_controllen = CMSG_SPACE(sizeof(int) * nfds);
		struct cmsghdr *c = CMSG_FIRSTHDR(&m);
		c->cmsg_level = SOL_SOCKET;
		c->cmsg_type = SCM_RIGHTS;
		c->cmsg_len = CMSG_LEN(sizeof(int) * nfds);
		memcpy(CMSG_DATA(c), fds, sizeof(int) * nfds);
	}
	ssize_t n = sendmsg(s, &m, MSG_NOSIGNAL);
	return n == (ssize_t)len ? 0 : -1;
}

/* ---- Vulkan state ---- */

struct buf {
	VkImage img;
	VkDeviceMemory mem;
	VkImageView view;
	int busy; /* with the viewer: presented or queued, not yet released */
};

static VkInstance inst;
static VkPhysicalDevice pd;
static VkDevice dev;
static VkQueue queue;
static uint32_t qfam;
static VkPipeline gpipe;
static VkPipelineLayout layout;
static VkCommandPool pool;
static VkCommandBuffer cmd;
static VkFence fence;
static struct buf bufs[MAXBUF];
static uint32_t W, H, NBUF, INST;
static int CHECK;
static VkBuffer rbuf;           /* CHECK: readback target, W*H*4, host-visible */
static VkDeviceMemory rmem;
static void *rmap;

static void readback_init(void) {
	VkBufferCreateInfo bci = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = (VkDeviceSize)W * H * 4,
		.usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT, .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
	VK(vkCreateBuffer(dev, &bci, NULL, &rbuf));
	VkMemoryRequirements mr;
	vkGetBufferMemoryRequirements(dev, rbuf, &mr);
	VkPhysicalDeviceMemoryProperties mp;
	vkGetPhysicalDeviceMemoryProperties(pd, &mp);
	/* Cached first: the CPU reads every byte for the CRC, and write-combined
	 * memory makes that ~700 ms per 1080p frame. */
	const VkMemoryPropertyFlags wants[2] = {
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_CACHED_BIT,
		VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT };
	uint32_t mt = UINT32_MAX;
	for (int w = 0; w < 2 && mt == UINT32_MAX; w++)
		for (uint32_t i = 0; i < mp.memoryTypeCount && mt == UINT32_MAX; i++)
			if ((mr.memoryTypeBits & (1u << i)) && (mp.memoryTypes[i].propertyFlags & wants[w]) == wants[w]) mt = i;
	if (mt == UINT32_MAX) DIE("no host-visible memory for the readback buffer");
	VkMemoryAllocateInfo mai = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = mr.size,
		.memoryTypeIndex = mt };
	VK(vkAllocateMemory(dev, &mai, NULL, &rmem));
	VK(vkBindBufferMemory(dev, rbuf, rmem, 0));
	VK(vkMapMemory(dev, rmem, 0, VK_WHOLE_SIZE, 0, &rmap));
}

static void vk_init(void) {
	VkApplicationInfo app = { .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
		.pApplicationName = "desklab-presenter", .apiVersion = VK_API_VERSION_1_3 };
	VkInstanceCreateInfo ici = { .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app };
	VK(vkCreateInstance(&ici, NULL, &inst));

	uint32_t n = 8;
	VkPhysicalDevice pds[8];
	VK(vkEnumeratePhysicalDevices(inst, &n, pds));
	pd = VK_NULL_HANDLE;
	for (uint32_t i = 0; i < n; i++) {
		VkPhysicalDeviceProperties p;
		vkGetPhysicalDeviceProperties(pds[i], &p);
		if (p.vendorID == 0x10de) { pd = pds[i]; printf("presenter: device %s, driver %u.%u\n", p.deviceName,
			p.driverVersion >> 22, (p.driverVersion >> 14) & 0xff); break; }
	}
	if (!pd) DIE("no NVIDIA device");

	uint32_t nq = 8;
	VkQueueFamilyProperties qp[8];
	vkGetPhysicalDeviceQueueFamilyProperties(pd, &nq, qp);
	for (qfam = 0; qfam < nq && !(qp[qfam].queueFlags & VK_QUEUE_GRAPHICS_BIT); qfam++)
		;
	if (qfam == nq) DIE("no graphics queue");

	static const char *exts[] = {
		VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME,
		VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME,
		VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME,
		VK_EXT_QUEUE_FAMILY_FOREIGN_EXTENSION_NAME,
	};
	float prio = 1.0f;
	VkDeviceQueueCreateInfo qci = { .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
		.queueFamilyIndex = qfam, .queueCount = 1, .pQueuePriorities = &prio };
	VkPhysicalDeviceVulkan13Features f13 = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
		.dynamicRendering = VK_TRUE };
	VkDeviceCreateInfo dci = { .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .pNext = &f13,
		.queueCreateInfoCount = 1, .pQueueCreateInfos = &qci,
		.enabledExtensionCount = sizeof exts / sizeof *exts, .ppEnabledExtensionNames = exts };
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

static VkShaderModule shader(const unsigned char *code, size_t len) {
	VkShaderModuleCreateInfo c = { .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
		.codeSize = len, .pCode = (const uint32_t *)code };
	VkShaderModule m;
	VK(vkCreateShaderModule(dev, &c, NULL, &m));
	return m;
}

static void pipeline_init(VkFormat fmt) {
	VkPushConstantRange pcr = { VK_SHADER_STAGE_FRAGMENT_BIT, 0, 16 };
	VkPipelineLayoutCreateInfo plci = { .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
		.pushConstantRangeCount = 1, .pPushConstantRanges = &pcr };
	VK(vkCreatePipelineLayout(dev, &plci, NULL, &layout));

	VkPipelineShaderStageCreateInfo st[2] = {
		{ .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT,
		  .module = shader(present_vert_spv, sizeof present_vert_spv), .pName = "main" },
		{ .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT,
		  .module = shader(present_frag_spv, sizeof present_frag_spv), .pName = "main" },
	};
	VkPipelineVertexInputStateCreateInfo vi = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO };
	VkPipelineInputAssemblyStateCreateInfo ia = { .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
		.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST };
	VkViewport vp = { 0, 0, (float)W, (float)H, 0, 1 };
	VkRect2D sc = { { 0, 0 }, { W, H } };
	VkPipelineViewportStateCreateInfo vps = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
		.viewportCount = 1, .pViewports = &vp, .scissorCount = 1, .pScissors = &sc };
	VkPipelineRasterizationStateCreateInfo rs = { .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
		.polygonMode = VK_POLYGON_MODE_FILL, .cullMode = VK_CULL_MODE_NONE, .lineWidth = 1 };
	VkPipelineMultisampleStateCreateInfo ms = { .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
		.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT };
	/* Blending on, so each overdraw instance costs real fill rate. */
	VkPipelineColorBlendAttachmentState cba = { .blendEnable = VK_TRUE,
		.srcColorBlendFactor = VK_BLEND_FACTOR_SRC_ALPHA, .dstColorBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
		.colorBlendOp = VK_BLEND_OP_ADD, .srcAlphaBlendFactor = VK_BLEND_FACTOR_ONE,
		.dstAlphaBlendFactor = VK_BLEND_FACTOR_ZERO, .alphaBlendOp = VK_BLEND_OP_ADD, .colorWriteMask = 0xf };
	VkPipelineColorBlendStateCreateInfo cb = { .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
		.attachmentCount = 1, .pAttachments = &cba };
	VkPipelineRenderingCreateInfo prci = { .sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
		.colorAttachmentCount = 1, .pColorAttachmentFormats = &fmt };
	VkGraphicsPipelineCreateInfo gpci = { .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .pNext = &prci,
		.stageCount = 2, .pStages = st, .pVertexInputState = &vi, .pInputAssemblyState = &ia,
		.pViewportState = &vps, .pRasterizationState = &rs, .pMultisampleState = &ms,
		.pColorBlendState = &cb, .layout = layout };
	VK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &gpci, NULL, &gpipe));
}

/* Modifiers the device can render to with one plane and export as a dma-buf. */
static int device_mods(VkFormat fmt, uint64_t *out, int max) {
	VkDrmFormatModifierPropertiesListEXT l = { .sType = VK_STRUCTURE_TYPE_DRM_FORMAT_MODIFIER_PROPERTIES_LIST_EXT };
	VkFormatProperties2 fp = { .sType = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2, .pNext = &l };
	vkGetPhysicalDeviceFormatProperties2(pd, fmt, &fp);
	VkDrmFormatModifierPropertiesEXT *p = calloc(l.drmFormatModifierCount, sizeof *p);
	l.pDrmFormatModifierProperties = p;
	vkGetPhysicalDeviceFormatProperties2(pd, fmt, &fp);
	int n = 0;
	for (uint32_t i = 0; i < l.drmFormatModifierCount && n < max; i++) {
		if (p[i].drmFormatModifierPlaneCount != 1 ||
		    !(p[i].drmFormatModifierTilingFeatures & VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT)) {
			printf("presenter: skip modifier 0x%016llx: planes %u features 0x%x\n",
			       (unsigned long long)p[i].drmFormatModifier, p[i].drmFormatModifierPlaneCount,
			       p[i].drmFormatModifierTilingFeatures);
			continue;
		}
		VkPhysicalDeviceImageDrmFormatModifierInfoEXT mi = {
			.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_DRM_FORMAT_MODIFIER_INFO_EXT,
			.drmFormatModifier = p[i].drmFormatModifier, .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
		VkPhysicalDeviceExternalImageFormatInfo ei = {
			.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO, .pNext = &mi,
			.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT };
		VkPhysicalDeviceImageFormatInfo2 ii = { .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2,
			.pNext = &ei, .format = fmt, .type = VK_IMAGE_TYPE_2D,
			.tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT,
			.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT };
		VkExternalImageFormatProperties ep = { .sType = VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES };
		VkImageFormatProperties2 ip = { .sType = VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2, .pNext = &ep };
		VkResult ir = vkGetPhysicalDeviceImageFormatProperties2(pd, &ii, &ip);
		if (ir != VK_SUCCESS ||
		    !(ep.externalMemoryProperties.externalMemoryFeatures & VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT)) {
			printf("presenter: skip modifier 0x%016llx: image query %d, external features 0x%x\n",
			       (unsigned long long)p[i].drmFormatModifier, ir,
			       ep.externalMemoryProperties.externalMemoryFeatures);
			continue;
		}
		if (ip.imageFormatProperties.maxExtent.width < W || ip.imageFormatProperties.maxExtent.height < H)
			continue;
		out[n++] = p[i].drmFormatModifier;
	}
	free(p);
	return n;
}

/* Create one buffer; returns its dma-buf fd and fills the import message. */
static int buf_create(struct buf *b, VkFormat fmt, const uint64_t *mods, int nmods, struct dlp_import *im) {
	VkImageDrmFormatModifierListCreateInfoEXT ml = {
		.sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_LIST_CREATE_INFO_EXT,
		.drmFormatModifierCount = (uint32_t)nmods, .pDrmFormatModifiers = mods };
	VkExternalMemoryImageCreateInfo emi = { .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
		.pNext = &ml, .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT };
	VkImageCreateInfo ici = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .pNext = &emi,
		.imageType = VK_IMAGE_TYPE_2D, .format = fmt, .extent = { W, H, 1 }, .mipLevels = 1,
		.arrayLayers = 1, .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT,
		.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
		.sharingMode = VK_SHARING_MODE_EXCLUSIVE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED };
	VK(vkCreateImage(dev, &ici, NULL, &b->img));

	VkMemoryRequirements mr;
	vkGetImageMemoryRequirements(dev, b->img, &mr);
	VkPhysicalDeviceMemoryProperties mp;
	vkGetPhysicalDeviceMemoryProperties(pd, &mp);
	uint32_t mt = UINT32_MAX;
	for (uint32_t i = 0; i < mp.memoryTypeCount; i++)
		if ((mr.memoryTypeBits & (1u << i)) &&
		    (mp.memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) { mt = i; break; }
	if (mt == UINT32_MAX) DIE("no device-local memory type for the image");
	VkMemoryDedicatedAllocateInfo ded = { .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO, .image = b->img };
	VkExportMemoryAllocateInfo ex = { .sType = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO, .pNext = &ded,
		.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT };
	VkMemoryAllocateInfo mai = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = &ex,
		.allocationSize = mr.size, .memoryTypeIndex = mt };
	VK(vkAllocateMemory(dev, &mai, NULL, &b->mem));
	VK(vkBindImageMemory(dev, b->img, b->mem, 0));

	PFN_vkGetImageDrmFormatModifierPropertiesEXT getmod =
		(void *)vkGetDeviceProcAddr(dev, "vkGetImageDrmFormatModifierPropertiesEXT");
	VkImageDrmFormatModifierPropertiesEXT mprop = { .sType = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_PROPERTIES_EXT };
	VK(getmod(dev, b->img, &mprop));
	VkImageSubresource sub = { .aspectMask = VK_IMAGE_ASPECT_MEMORY_PLANE_0_BIT_EXT };
	VkSubresourceLayout sl;
	vkGetImageSubresourceLayout(dev, b->img, &sub, &sl);

	PFN_vkGetMemoryFdKHR getfd = (void *)vkGetDeviceProcAddr(dev, "vkGetMemoryFdKHR");
	VkMemoryGetFdInfoKHR gfi = { .sType = VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR, .memory = b->mem,
		.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT };
	int fd = -1;
	VK(getfd(dev, &gfi, &fd));

	VkImageViewCreateInfo vci = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = b->img,
		.viewType = VK_IMAGE_VIEW_TYPE_2D, .format = fmt,
		.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
	VK(vkCreateImageView(dev, &vci, NULL, &b->view));

	memset(im, 0, sizeof *im);
	im->hdr.type = DLP_IMPORT;
	im->hdr.size = sizeof *im;
	im->fourcc = DRM_FORMAT_XRGB8888;
	im->width = W;
	im->height = H;
	im->n_planes = 1;
	im->modifier = mprop.drmFormatModifier;
	im->planes[0].offset = (uint32_t)sl.offset;
	im->planes[0].stride = (uint32_t)sl.rowPitch;
	return fd;
}

static uint32_t render(struct buf *b, uint32_t frame) {
	VK(vkResetCommandBuffer(cmd, 0));
	VkCommandBufferBeginInfo bi = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
		.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
	VK(vkBeginCommandBuffer(cmd, &bi));
	/* Take the image back from the compositor; its old contents are not needed. */
	VkImageMemoryBarrier acq = { .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
		.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
		.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED, .newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
		.srcQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT, .dstQueueFamilyIndex = qfam,
		.image = b->img, .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
	vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
			     0, 0, NULL, 0, NULL, 1, &acq);
	VkRenderingAttachmentInfo ca = { .sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO, .imageView = b->view,
		.imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
		.storeOp = VK_ATTACHMENT_STORE_OP_STORE };
	VkRenderingInfo ri = { .sType = VK_STRUCTURE_TYPE_RENDERING_INFO, .renderArea = { { 0, 0 }, { W, H } },
		.layerCount = 1, .colorAttachmentCount = 1, .pColorAttachments = &ca };
	vkCmdBeginRendering(cmd, &ri);
	vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, gpipe);
	uint32_t pc[4] = { frame, W, H, 0 };
	vkCmdPushConstants(cmd, layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof pc, pc);
	vkCmdDraw(cmd, 3, INST, 0, 0);
	vkCmdEndRendering(cmd);
	VkImageLayout last = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
	VkAccessFlags last_access = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
	VkPipelineStageFlags last_stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
	if (CHECK) {
		VkImageMemoryBarrier tb = acq;
		tb.srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
		tb.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
		tb.oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
		tb.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
		tb.srcQueueFamilyIndex = tb.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
		vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
				     0, 0, NULL, 0, NULL, 1, &tb);
		VkBufferImageCopy region = { .imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 },
			.imageExtent = { W, H, 1 } };
		vkCmdCopyImageToBuffer(cmd, b->img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, rbuf, 1, &region);
		VkBufferMemoryBarrier hb = { .sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
			.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT,
			.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
			.buffer = rbuf, .size = VK_WHOLE_SIZE };
		vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
				     0, 0, NULL, 1, &hb, 0, NULL);
		last = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
		last_access = VK_ACCESS_TRANSFER_READ_BIT;
		last_stage = VK_PIPELINE_STAGE_TRANSFER_BIT;
	}
	/* Hand it to the compositor: GENERAL layout, foreign queue family. */
	VkImageMemoryBarrier rel = acq;
	rel.srcAccessMask = last_access;
	rel.dstAccessMask = 0;
	rel.oldLayout = last;
	rel.newLayout = VK_IMAGE_LAYOUT_GENERAL;
	rel.srcQueueFamilyIndex = qfam;
	rel.dstQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT;
	vkCmdPipelineBarrier(cmd, last_stage, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, NULL, 0, NULL, 1, &rel);
	VK(vkEndCommandBuffer(cmd));
	VkSubmitInfo si = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd };
	VK(vkResetFences(dev, 1, &fence));
	VK(vkQueueSubmit(queue, 1, &si, fence));
	VK(vkWaitForFences(dev, 1, &fence, VK_TRUE, 2000000000ull));
	if (!CHECK) return 0;
	VkMappedMemoryRange mrg = { .sType = VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE, .memory = rmem, .size = VK_WHOLE_SIZE };
	VK(vkInvalidateMappedMemoryRanges(dev, 1, &mrg));
	return dlp_crc32(0, rmap, (size_t)W * H * 4);
}

static int cmp_u64(const void *a, const void *b) {
	uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
	return x < y ? -1 : x > y;
}

/*
 * Guest mode. No socket: each buffer's dma-buf is turned into a GEM handle on
 * the virtio-nvgpu render node, and NVGPU_PRESENT names it.
 *
 * Step 2 (sync v1): the render node delivers the viewer's messages as DRM
 * events. Render on FRAME_DONE into a buffer the viewer has released; with
 * FPS>0, also wait for the frame's time slot. When no viewer is connected
 * (out_flags has no VIEWER bit) nothing will come back, so buffers are free
 * at once and FPS (default 60) paces. A second without any event counts as a
 * stall and frees every buffer, so a lost event costs time, not a hang.
 */
static int guest_main(const char *node, VkFormat fmt, long frames, long fps, long seq0, const char *modenv) {
	int dfd = open(node, O_RDWR | O_CLOEXEC);
	if (dfd < 0) DIE("open %s: %s", node, strerror(errno));
	uint64_t mods[64];
	int nm = device_mods(fmt, mods, 64);
	if (modenv && strcmp(modenv, "auto")) {
		uint64_t want = !strcmp(modenv, "linear") ? DRM_FORMAT_MOD_LINEAR : strtoull(modenv, NULL, 0);
		int k = 0;
		for (int i = 0; i < nm; i++)
			if (mods[i] == want) mods[k++] = want;
		nm = k;
	}
	if (!nm) DIE("no usable modifier%s", modenv ? " (MODIFIER forced)" : "");
	for (int i = 0; i < nm; i++) printf("presenter: device modifier 0x%016llx\n", (unsigned long long)mods[i]);
	struct dlp_import ims[MAXBUF];
	uint32_t gem[MAXBUF];
	int64_t backend_id[MAXBUF];
	for (uint32_t i = 0; i < NBUF; i++) {
		int fd = buf_create(&bufs[i], fmt, mods, nm, &ims[i]);
		struct nvgpu_prime_handle ph = { .fd = fd };
		if (ioctl(dfd, NVGPU_IOCTL_PRIME_FD_TO_HANDLE, &ph)) DIE("PRIME_FD_TO_HANDLE: %s", strerror(errno));
		gem[i] = ph.handle;
		backend_id[i] = -1;
		close(fd);
		printf("presenter: buffer %u %ux%u modifier 0x%016llx offset %u stride %u gem %u\n", i, W, H,
		       (unsigned long long)ims[i].modifier, ims[i].planes[0].offset, ims[i].planes[0].stride, gem[i]);
	}
	fflush(stdout);
	uint64_t *render_ns = calloc((size_t)frames, sizeof *render_ns), *present_ns = calloc((size_t)frames, sizeof *present_ns);
	uint64_t *cb_ns = calloc((size_t)frames, sizeof *cb_ns); /* FRAME_DONE received -> PRESENT issued */
	long n_cb = 0, ev_frame = 0, ev_release = 0, ev_presented = 0, ev_discarded = 0, ev_gone = 0, stalls = 0, unpaced = 0;
	struct rusage r0, r1;
	getrusage(RUSAGE_SELF, &r0);
	uint64_t t0 = now_ns(), period = fps > 0 ? 1000000000ull / (uint64_t)fps : 0;
	uint64_t t_frame_done = 0;
	int want = 1; /* the first frame goes without waiting */
	long f = 0;
	while (f < frames) {
		int bi = -1;
		if (want)
			for (uint32_t i = 0; i < NBUF; i++)
				if (!bufs[i].busy) { bi = (int)i; break; }
		if (bi >= 0) {
			if (period) {
				uint64_t at = t0 + (uint64_t)f * period;
				struct timespec ts = { (time_t)(at / 1000000000ull), (long)(at % 1000000000ull) };
				clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &ts, NULL);
			}
			struct drm_nvgpu_present p = { .handle = gem[bi], .fourcc = ims[bi].fourcc, .width = W, .height = H,
				.n_planes = 1, .modifier = ims[bi].modifier, .seq = (uint64_t)(seq0 + f) };
			p.planes[0].offset = ims[bi].planes[0].offset;
			p.planes[0].stride = ims[bi].planes[0].stride;
			p.t_submit_ns = now_ns();
			uint32_t crc = render(&bufs[bi], (uint32_t)f);
			p.t_ready_ns = now_ns();
			render_ns[f] = p.t_ready_ns - p.t_submit_ns;
			if (ioctl(dfd, DRM_IOCTL_NVGPU_PRESENT, &p)) DIE("NVGPU_PRESENT (frame %ld): %s", f, strerror(errno));
			uint64_t t_done = now_ns();
			present_ns[f] = t_done - p.t_ready_ns;
			if (t_frame_done) cb_ns[n_cb++] = t_done - t_frame_done;
			t_frame_done = 0;
			backend_id[bi] = p.buffer_id;
			if (p.out_flags & NVGPU_PRESENT_EXPORTED)
				printf("presenter: buffer %d exported by the backend as id %u\n", bi, p.buffer_id);
			if (CHECK) printf("presenter: seq %ld buffer %u crc 0x%08x\n", seq0 + f, p.buffer_id, crc);
			f++;
			if (p.out_flags & NVGPU_PRESENT_VIEWER) {
				bufs[bi].busy = 1;
				want = 0;
			} else {
				/* Nobody watching: no events will come; pace by the clock. */
				unpaced++;
				if (!period) period = 1000000000ull / 60, t0 = now_ns() - (uint64_t)f * period;
			}
			continue;
		}
		struct pollfd pfd = { .fd = dfd, .events = POLLIN };
		int pr = poll(&pfd, 1, 1000);
		if (pr < 0 && errno == EINTR) continue;
		if (pr <= 0) {
			stalls++;
			for (uint32_t i = 0; i < NBUF; i++) bufs[i].busy = 0;
			want = 1;
			continue;
		}
		char evbuf[4096];
		ssize_t n = read(dfd, evbuf, sizeof evbuf);
		for (ssize_t off = 0; n > 0 && off + (ssize_t)sizeof(struct nvgpu_drm_event) <= n;) {
			struct drm_nvgpu_event_present *e = (void *)(evbuf + off);
			if (e->base.length < sizeof e->base) break;
			if (e->base.type == DRM_NVGPU_EVENT_PRESENT && e->base.length >= sizeof *e) {
				if (e->flags & NVGPU_EV_VIEWER_GONE) ev_gone++;
				switch (e->kind) {
				case NVGPU_EV_FRAME_DONE:
					ev_frame++;
					want = 1;
					if (!t_frame_done) t_frame_done = now_ns();
					break;
				case NVGPU_EV_RELEASE:
					ev_release++;
					for (uint32_t i = 0; i < NBUF; i++)
						if (backend_id[i] == (int64_t)e->buffer_id) bufs[i].busy = 0;
					break;
				case NVGPU_EV_PRESENTED:
					ev_presented++;
					if (e->flags & 0x100) ev_discarded++;
					break;
				}
			}
			off += e->base.length;
		}
	}
	uint64_t t1 = now_ns();
	getrusage(RUSAGE_SELF, &r1);
	double cpu = ((r1.ru_utime.tv_sec - r0.ru_utime.tv_sec) + (r1.ru_stime.tv_sec - r0.ru_stime.tv_sec)) * 1e3 +
		     ((r1.ru_utime.tv_usec - r0.ru_utime.tv_usec) + (r1.ru_stime.tv_usec - r0.ru_stime.tv_usec)) / 1e3;
	qsort(render_ns, (size_t)frames, sizeof *render_ns, cmp_u64);
	qsort(present_ns, (size_t)frames, sizeof *present_ns, cmp_u64);
	qsort(cb_ns, (size_t)n_cb, sizeof *cb_ns, cmp_u64);
#define GP(a, q) ((a)[(size_t)((q) / 100.0 * (double)(frames - 1) + 0.5)] / 1e6)
#define CP(q) (n_cb ? cb_ns[(size_t)((q) / 100.0 * (double)(n_cb - 1) + 0.5)] / 1e6 : 0.0)
	printf("presenter: guest %ld frames in %.2f s = %.1f fps; render+wait p50 %.3f p99 %.3f ms; "
	       "NVGPU_PRESENT round trip p50 %.3f p99 %.3f max %.3f ms; cpu %.3f ms/frame\n", frames, (t1 - t0) / 1e9,
	       frames / ((t1 - t0) / 1e9), GP(render_ns, 50), GP(render_ns, 99), GP(present_ns, 50), GP(present_ns, 99),
	       present_ns[frames - 1] / 1e6, cpu / (double)frames);
	printf("presenter: events frame_done %ld release %ld presented %ld (discarded %ld) viewer_gone %ld; "
	       "stalls %ld; unpaced %ld; frame_done->present p50 %.3f p99 %.3f ms (%ld)\n", ev_frame, ev_release,
	       ev_presented, ev_discarded, ev_gone, stalls, unpaced, CP(50), CP(99), n_cb);
	fflush(stdout);
	close(dfd);
	return 0;
}

int main(int argc, char **argv) {
	if (argc != 2) DIE("usage: presenter SOCKET | presenter /dev/dri/renderDN");
	W = (uint32_t)envl("W", 1920);
	H = (uint32_t)envl("H", 1080);
	long frames = envl("FRAMES", 600);
	NBUF = (uint32_t)envl("BUFFERS", 3);
	INST = (uint32_t)envl("INSTANCES", 1);
	long fps = envl("FPS", 0);
	CHECK = (int)envl("CHECK", 0);
	const char *modenv = getenv("MODIFIER");
	if (NBUF < 2 || NBUF > MAXBUF) DIE("BUFFERS must be 2..%d", MAXBUF);
	if (INST < 1) INST = 1;

	vk_init();
	const VkFormat fmt = VK_FORMAT_B8G8R8A8_UNORM; /* = DRM XRGB8888/ARGB8888 */
	pipeline_init(fmt);
	if (CHECK) readback_init();
	if (!strncmp(argv[1], "/dev/", 5))
		return guest_main(argv[1], fmt, frames, fps, envl("SEQ0", 0), modenv);

	int ls = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
	struct sockaddr_un sa = { .sun_family = AF_UNIX };
	snprintf(sa.sun_path, sizeof sa.sun_path, "%s", argv[1]);
	unlink(sa.sun_path);
	if (ls < 0 || bind(ls, (void *)&sa, sizeof sa) || listen(ls, 1)) DIE("listen %s: %s", argv[1], strerror(errno));
	printf("presenter: waiting for the viewer on %s\n", argv[1]);
	fflush(stdout);
	int s = accept4(ls, NULL, NULL, SOCK_CLOEXEC);
	if (s < 0) DIE("accept: %s", strerror(errno));

	/* HELLO: what the compositor takes for XRGB8888. */
	static union { struct dlp_hello h; char raw[sizeof(struct dlp_hello) + DLP_MAX_FORMATS * sizeof(struct dlp_format)]; } hm;
	ssize_t n = recv(s, &hm, sizeof hm, 0);
	if (n < (ssize_t)sizeof hm.h || hm.h.hdr.type != DLP_HELLO) DIE("expected HELLO");
	uint64_t dmods[64], mods[64];
	int ndm = device_mods(fmt, dmods, 64), nm = 0;
	uint64_t force = 0;
	int forced = 0;
	if (modenv && strcmp(modenv, "auto")) {
		forced = 1;
		force = !strcmp(modenv, "linear") ? DRM_FORMAT_MOD_LINEAR : strtoull(modenv, NULL, 0);
	}
	for (int i = 0; i < ndm; i++) {
		int ok = 0;
		for (uint32_t j = 0; j < hm.h.n_formats && j < DLP_MAX_FORMATS; j++)
			if (hm.h.formats[j].fourcc == DRM_FORMAT_XRGB8888 && hm.h.formats[j].modifier == dmods[i]) ok = 1;
		printf("presenter: device modifier 0x%016llx %s\n", (unsigned long long)dmods[i],
		       ok ? "(compositor takes it)" : "(not offered by the compositor)");
		if (ok && (!forced || dmods[i] == force)) mods[nm++] = dmods[i];
	}
	if (!nm) DIE("no modifier both the device and the compositor take%s", forced ? " (MODIFIER forced)" : "");

	for (uint32_t i = 0; i < NBUF; i++) {
		struct dlp_import im;
		int fd = buf_create(&bufs[i], fmt, mods, nm, &im);
		im.buffer_id = i;
		printf("presenter: buffer %u %ux%u modifier 0x%016llx offset %u stride %u\n", i, W, H,
		       (unsigned long long)im.modifier, im.planes[0].offset, im.planes[0].stride);
		if (sock_send(s, &im, sizeof im, &fd, 1)) DIE("send IMPORT: %s", strerror(errno));
		close(fd);
	}
	fflush(stdout);

	uint64_t *render_ns = calloc((size_t)frames, sizeof *render_ns);
	struct rusage r0, r1;
	getrusage(RUSAGE_SELF, &r0);
	uint64_t t0 = now_ns(), period = fps > 0 ? 1000000000ull / (uint64_t)fps : 0;
	long sent = 0;
	int want = 1; /* render the first frame without waiting for a callback */
	while (sent < frames) {
		if (want) {
			int bi = -1;
			for (uint32_t i = 0; i < NBUF; i++)
				if (!bufs[i].busy) { bi = (int)i; break; }
			if (bi >= 0) {
				if (period) {
					uint64_t at = t0 + (uint64_t)sent * period;
					struct timespec ts = { (time_t)(at / 1000000000ull), (long)(at % 1000000000ull) };
					clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &ts, NULL);
				}
				struct dlp_present p = { .hdr = { DLP_PRESENT, sizeof p }, .buffer_id = (uint32_t)bi,
							 .seq = (uint64_t)sent };
				p.t_submit_ns = now_ns();
				uint32_t crc = render(&bufs[bi], (uint32_t)sent);
				p.t_ready_ns = now_ns();
				if (CHECK) printf("presenter: seq %ld buffer %d crc 0x%08x\n", sent, bi, crc);
				render_ns[sent] = p.t_ready_ns - p.t_submit_ns;
				bufs[bi].busy = 1;
				if (sock_send(s, &p, sizeof p, NULL, 0)) DIE("send PRESENT: %s", strerror(errno));
				sent++;
				want = 0;
				continue;
			}
		}
		struct pollfd pfd = { .fd = s, .events = POLLIN };
		if (poll(&pfd, 1, 5000) <= 0) DIE("viewer silent for 5 s (frame %ld)", sent);
		union { struct dlp_hdr h; struct dlp_release r; struct dlp_frame_done f; struct dlp_presented p; char raw[64]; } m;
		n = recv(s, &m, sizeof m, 0);
		if (n <= 0) DIE("viewer went away at frame %ld", sent);
		switch (m.h.type) {
		case DLP_RELEASE:
			if (m.r.buffer_id < NBUF) bufs[m.r.buffer_id].busy = 0;
			break;
		case DLP_FRAME_DONE:
			want = 1;
			break;
		case DLP_PRESENTED:
			break; /* the viewer logs these; the producer only paces on FRAME_DONE */
		}
	}
	uint64_t t1 = now_ns();
	getrusage(RUSAGE_SELF, &r1);
	double cpu = ((r1.ru_utime.tv_sec - r0.ru_utime.tv_sec) + (r1.ru_stime.tv_sec - r0.ru_stime.tv_sec)) * 1e3 +
		     ((r1.ru_utime.tv_usec - r0.ru_utime.tv_usec) + (r1.ru_stime.tv_usec - r0.ru_stime.tv_usec)) / 1e3;
	qsort(render_ns, (size_t)frames, sizeof *render_ns, cmp_u64);
#define PCT(p) (render_ns[(size_t)((p) / 100.0 * (double)(frames - 1) + 0.5)] / 1e6)
	printf("presenter: %ld frames in %.2f s = %.1f fps; render+wait p50 %.3f p99 %.3f max %.3f ms; cpu %.3f ms/frame\n",
	       frames, (t1 - t0) / 1e9, frames / ((t1 - t0) / 1e9), PCT(50), PCT(99), render_ns[frames - 1] / 1e6,
	       cpu / (double)frames);
	/* Give the viewer the last feedback, then hang up; it prints its summary on EOF. */
	usleep(200000);
	close(s);
	unlink(sa.sun_path);
	return 0;
}
