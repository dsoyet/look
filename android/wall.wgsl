// Both eyes index the same geometry and sample the same cached unorm views.
struct Eye {
    clip: mat4x4f,
    pointer: vec2f,
    loading: f32,
}
struct Instance {
    rect: vec4f,
    // selection, caption top, caption height, overlay
    options: vec4f,
    aspect: f32,
}
@group(0) @binding(0) var<uniform> eye: Eye;
@group(0) @binding(1) var<uniform> surfaces: array<Instance,29>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var captions: texture_2d<f32>;
@group(1) @binding(0) var preview: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) logical: vec2f,
    @location(2) @interpolate(flat) options: vec4f,
    @location(3) @interpolate(flat) aspect: f32,
}
@vertex fn vs(@location(0) position: vec3f, @location(1) uv: vec2f,
              @builtin(instance_index) slot: u32) -> Vertex {
    let tile = surfaces[slot];
    if eye.loading > 0. && u32(eye.loading) != slot + 1u {
        return Vertex(vec4f(0., 0., 2., 1.), uv, uv, tile.options, tile.aspect);
    }
    return Vertex(eye.clip * vec4f(position, 1), uv, tile.rect.xy + uv * tile.rect.zw,
                  tile.options, tile.aspect);
}
fn linear(rgb: vec3f) -> vec3f {
    return select(pow((rgb+0.055)/1.055, vec3f(2.4)), rgb/12.92, rgb <= vec3f(0.04045));
}

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    let overlay = v.options.w > 0.0;
    let size = vec2f(textureDimensions(preview));
    let crop = min(size.x / v.aspect, size.y) * vec2f(v.aspect, 1.) / size;
    let uv = select(0.5 + (v.uv-0.5)*crop, v.uv, overlay);
    let texel = textureSampleLevel(preview, linear_sampler, uv, 0.);
    var color = vec4f(texel.rgb, select(1.0, texel.a, overlay));
    if !overlay {
        let row = (v.uv.y - 0.875)*10.;
        if v.options.z > 0.0 && row >= 0. && row < 1. {
            let pos = vec2f(v.uv.x, v.options.y + v.options.z*row);
            let text = textureSampleLevel(captions, linear_sampler, pos, 0.);
            color = vec4f(text.rgb + color.rgb * (1.0 - text.a),1.);
        }
        let edge = min(v.uv, 1.0 - v.uv);
        let inner = min(edge.x,edge.y);
        if v.options.x > 0. && max(edge.x,edge.y) < 0.116 && inner > 0.018 && inner < 0.038 {
            let blue = vec3f(135,215,255)/255.;
            let outline = vec3f(16,44,67)/255.;
            color = vec4f(select(outline,blue,inner>0.021 && inner<0.035),1.);
        }
    }
    let d = distance(v.logical, eye.pointer);
    if d < 7. && v.options.w >= 0. && v.options.w <= 1. {
        color = vec4f(vec3f(1.0 - smoothstep(4.0, 5.0, d)),1.);
    }
    return vec4f(linear(color.rgb),color.a);
}
