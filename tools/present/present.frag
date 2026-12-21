#version 450
// Moving content that shows tearing, shear (pitch errors) and dropped frames:
// a gradient, 45-degree stripes (a stride error bends them), a bar that steps a
// fixed distance every frame, and a frame counter as 16 binary cells on top.
layout(push_constant) uniform PC {
    uint frame;
    uint w;
    uint h;
    uint pad;
} pc;
layout(location = 0) out vec4 o;

void main() {
    vec2 px = gl_FragCoord.xy;
    vec2 uv = px / vec2(pc.w, pc.h);
    vec3 c = vec3(uv.x, uv.y, 0.35);
    float stripe = step(0.5, fract((px.x + px.y) / 64.0));
    c *= 0.75 + 0.25 * stripe;
    float barx = float((pc.frame * 8u) % pc.w);
    if (abs(px.x - barx) < 6.0) c = vec3(1.0);
    if (px.y < 24.0) {
        uint cell = uint(px.x) / 24u;
        if (cell < 16u) c = ((pc.frame >> (15u - cell)) & 1u) != 0u ? vec3(1, 0.2, 0.2) : vec3(0.1);
    }
    o = vec4(c, 1.0);
}
