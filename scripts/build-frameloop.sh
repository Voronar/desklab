#!/usr/bin/env bash
# Build build/exp1/frameloop: upstream's offscreen-draw (correctness checks
# unchanged) plus a timed loop that resubmits the frame N times and reports
# submit -> fence-signalled latency. Same binary runs on host and in the guest,
# so the difference is the virtualisation cost of the GPU completion path.
#
#   FRAMES=600 MODE=draw|readback INSTANCES=1 frameloop   (env, defaults shown)
#   draw:     clear + triangle at WxH, no copy back
#   readback: also copies the WxH image to a host-visible buffer each frame
#   INSTANCES=n draws the triangle n times (overdraw) for a GPU-heavy frame
#   cpu= is this process's user+sys CPU per frame (spin vs sleep waits)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
src=$root/upstream/virtio-nvgpu/scripts/rig/image
out=$root/build/exp1
W=${W:-1920} H=${H:-1080}
work=$out/frameloop-src
mkdir -p "$work"

python3 -I - "$src/offscreen-draw.c" "$work/frameloop.c" <<'EOF'
import sys
s = open(sys.argv[1]).read()
def rep(old, new):
    global s
    assert s.count(old) == 1, old[:50]
    s = s.replace(old, new)
rep("#define W 256\n#define H 256\n", "#ifndef W\n#define W 256\n#endif\n#ifndef H\n#define H 256\n#endif\n")
rep("#include <stdint.h>\n", "#include <stdint.h>\n#include <time.h>\n#include <sys/resource.h>\n")
loop = r'''
    // ---- desklab: timed loop ----
    {
        const char *fe = getenv("FRAMES"), *me = getenv("MODE");
        int frames = fe ? atoi(fe) : 600;
        int readback = me && !strcmp(me, "readback");
        const char *ie = getenv("INSTANCES");
        uint32_t inst = ie ? (uint32_t)atoi(ie) : 1;
        if (inst < 1) inst = 1;
        if (frames < 1) frames = 1;
        VkCommandBuffer c2;
        VK(vkAllocateCommandBuffers(dev, &cbai, &c2));
        VkCommandBufferBeginInfo b2 = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO };
        VK(vkBeginCommandBuffer(c2, &b2));
        vkCmdBeginRenderPass(c2, &rpbi, VK_SUBPASS_CONTENTS_INLINE);
        vkCmdBindPipeline(c2, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
        vkCmdDraw(c2, 3, inst, 0, 0);
        vkCmdEndRenderPass(c2);
        if (readback) {
            vkCmdCopyImageToBuffer(c2, img, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, buf, 1, &region);
            vkCmdPipelineBarrier(c2, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
                                 0, 1, &hostBarrier, 0, NULL, 0, NULL);
        }
        VK(vkEndCommandBuffer(c2));
        VkSubmitInfo s2 = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
                            .commandBufferCount = 1, .pCommandBuffers = &c2 };
        double *ms = malloc(sizeof *ms * (size_t)frames), sum = 0;
        struct timespec a, b, t0, t1;
        struct rusage r0, r1;
        getrusage(RUSAGE_SELF, &r0);
        clock_gettime(CLOCK_MONOTONIC, &t0);
        for (int i = 0; i < frames; i++) {
            VK(vkResetFences(dev, 1, &fence));
            clock_gettime(CLOCK_MONOTONIC, &a);
            VK(vkQueueSubmit(queue, 1, &s2, fence));
            VK(vkWaitForFences(dev, 1, &fence, VK_TRUE, 2ULL * 1000 * 1000 * 1000));
            clock_gettime(CLOCK_MONOTONIC, &b);
            ms[i] = (b.tv_sec - a.tv_sec) * 1e3 + (b.tv_nsec - a.tv_nsec) / 1e6;
            sum += ms[i];
        }
        clock_gettime(CLOCK_MONOTONIC, &t1);
        getrusage(RUSAGE_SELF, &r1);
#define TV(t) ((t).tv_sec * 1e3 + (t).tv_usec / 1e3)
        double cpu = (TV(r1.ru_utime) - TV(r0.ru_utime) + TV(r1.ru_stime) - TV(r0.ru_stime)) / frames;
        double wall = (t1.tv_sec - t0.tv_sec) + (t1.tv_nsec - t0.tv_nsec) / 1e9;
        for (int i = 1; i < frames; i++)          // insertion sort: N is small
            for (int j = i; j > 0 && ms[j - 1] > ms[j]; j--) { double t = ms[j]; ms[j] = ms[j - 1]; ms[j - 1] = t; }
#define PCT(p) ms[(int)((p) / 100.0 * (frames - 1) + 0.5)]
        printf("GUEST: frameloop %dx%d mode=%s inst=%u frames=%d mean=%.3f p50=%.3f p95=%.3f p99=%.3f max=%.3f ms cpu=%.3f ms/frame rate=%.0f/s\n",
               W, H, readback ? "readback" : "draw", inst, frames, sum / frames,
               PCT(50), PCT(95), PCT(99), ms[frames - 1], cpu, frames / wall);
        free(ms);
    }
'''
rep("    vkUnmapMemory(dev, bmem);\n", "    vkUnmapMemory(dev, bmem);\n" + loop)
open(sys.argv[2], "w").write(s)
EOF

compile() { glslangValidator -V -o "$2" "$1" >/dev/null; }
for s in vert frag; do
  compile "$src/offscreen.$s" "$work/$s.spv"
  { echo "static const unsigned char offscreen_${s}_spv[] = {"
    od -An -tx1 -v < "$work/$s.spv" | sed 's/ \([0-9a-f][0-9a-f]\)/0x\1,/g'
    echo "};"
  } > "$work/offscreen_$s.h"
done
gcc -O2 -Wall -DW="$W" -DH="$H" -I"$work" -o "$out/frameloop" "$work/frameloop.c" -lvulkan
echo "built: $out/frameloop (${W}x${H})"
