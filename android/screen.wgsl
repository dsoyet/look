@group(0) @binding(0) var<uniform> pointer: vec2f;
@group(0) @binding(1) var screen: texture_2d<f32>;

fn corner(i: u32) -> vec2f {
    return array(vec2f(0,0), vec2f(1,0), vec2f(0,1),
                 vec2f(1,0), vec2f(1,1), vec2f(0,1))[i];
}

fn cursor(p: vec2f) -> vec4f {
    let d = distance(pointer, p);
    return vec4f(vec3f(1.0 - smoothstep(4.0, 5.0, d)), 1.0 - smoothstep(6.0,7.0,d));
}

// On mutable swapchains draw only the small cursor over the encoded Canvas.
@vertex fn cursor_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = pointer + (corner(i) - 0.5) * 16.0;
    return vec4f((p / vec2f(1280,960) - 0.5) * vec2f(2,-2), 0, 1);
}

@fragment fn cursor_fs(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return cursor(p.xy);
}

// Fallback only. The sRGB source view decodes the encoded Canvas and the
// sRGB attachment re-encodes it. One texel per pixel, no filtering.
@vertex fn screen_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f((corner(i) - 0.5) * vec2f(2,-2), 0, 1);
}

@fragment fn screen_fs(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let color = textureLoad(screen, vec2i(p.xy), 0);
    let c = cursor(p.xy);
    return vec4f(mix(color.rgb, c.rgb, c.a), 1.0);
}

// Fallback for runtimes without XR_KHR_composition_layer_cylinder.
// The physical width follows the arc. Z uses the same units as X.
struct Surface {
    clip: array<mat4x4f, 2>,
    angle: f32,
}
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}
@group(0) @binding(2) var<uniform> surface: Surface;
@group(0) @binding(3) var linear_sampler: sampler;

@vertex fn mesh_vs(@builtin(vertex_index) i: u32,
                   @builtin(instance_index) eye: u32) -> Vertex {
    let c = corner(i % 6u);
    let uv = vec2f((f32(i / 6u) + c.x) / 64.0, c.y);
    let a = surface.angle * (uv.x - 0.5);
    let r = 2.0 / surface.angle;
    let point = vec4f(r * sin(a), 1.0 - 2.0 * uv.y, r * (1.0 - cos(a)), 1);
    return Vertex(surface.clip[eye] * point, uv);
}

@fragment fn mesh_fs(v: Vertex) -> @location(0) vec4f {
    let color = textureSampleLevel(screen, linear_sampler, v.uv, 0.);
    let c = cursor(v.uv * vec2f(textureDimensions(screen)));
    return vec4f(mix(color.rgb, c.rgb, c.a), 1.);
}
