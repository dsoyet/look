struct Out {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) tint: vec3f,
}
@group(0) @binding(0) var img: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
@vertex fn vs(@location(0) p: vec2f, @location(1) uv: vec2f, @location(2) tint:vec3f) -> Out {
    return Out(vec4f(p,0,1),uv,tint);
}
@fragment fn fs(i:Out)->@location(0) vec4f {
    return textureSample(img,smp,i.uv)*vec4f(i.tint,1);
}
