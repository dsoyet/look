struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}
struct Screen {
    mvp: mat4x4f,
    pointer: vec2f,
}
@group(0) @binding(0) var<uniform> params: Screen;
@group(0) @binding(1) var screen: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;

@vertex fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = array(vec2f(0,0), vec2f(1,0), vec2f(0,1),
                   vec2f(1,0), vec2f(1,1), vec2f(0,1))[i];
    // 2.4 x 1.8 metres, two metres in front of the initial binocular pose.
    let xy = (uv - 0.5) * vec2f(2.4, -1.8);
    return Vertex(params.mvp * vec4f(xy, -2, 1), uv);
}

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    let color = textureSample(screen, smp, v.uv);
    let d = distance(params.pointer, v.uv * vec2f(1280,960));
    let cursor = vec4f(vec3f(1.0 - smoothstep(4.0, 5.0, d)), 1.0);
    return mix(cursor, color, smoothstep(6.0,7.0,d));
}
