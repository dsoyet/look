struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}
@group(0) @binding(0) var<uniform> mvp: mat4x4f;
@group(0) @binding(1) var screen: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;

@vertex fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = array(vec2f(0,0), vec2f(1,0), vec2f(0,1),
                   vec2f(1,0), vec2f(1,1), vec2f(0,1))[i];
    // 2.4 x 1.8 metres, two metres in front of the initial binocular pose.
    let xy = (uv - 0.5) * vec2f(2.4, -1.8);
    return Vertex(mvp * vec4f(xy, -2, 1), uv);
}

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    return textureSample(screen, smp, v.uv);
}
