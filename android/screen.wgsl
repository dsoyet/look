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
