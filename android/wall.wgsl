// Both eyes index the same geometry and sample the same cached unorm views.
struct Eye {
    clip: mat4x4f,
    pointer: vec2f,
}
struct Instance {
    model: mat4x4f,
    rect: vec4f,
    // selection, caption top, caption height, overlay
    options: vec4f,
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
}
@vertex fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) slot: u32) -> Vertex {
    let uv = array(vec2f(0,0), vec2f(1,0), vec2f(0,1),
                   vec2f(1,0), vec2f(1,1), vec2f(0,1))[i];
    let tile = surfaces[slot];
    let local = vec4f((uv - 0.5) * vec2f(1,-1),0,1);
    return Vertex(eye.clip * tile.model * local, uv, tile.rect.xy + uv * tile.rect.zw, tile.options);
}
fn linear(rgb: vec3f) -> vec3f {
    return select(pow((rgb+0.055)/1.055, vec3f(2.4)), rgb/12.92, rgb <= vec3f(0.04045));
}

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    let overlay = v.options.w > 0.0;
    let size = vec2f(textureDimensions(preview));
    let crop = min(size.x,size.y)/size;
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
