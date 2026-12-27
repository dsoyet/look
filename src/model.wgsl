struct Params {
    vp: mat4x4f,
    world: mat4x4f,
    normal: mat4x4f,
    eye: vec4f,
    color: vec4f,
    material: vec4f,
}
struct Out {
    @builtin(position) clip: vec4f,
    @location(0) pos: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
}
@group(0) @binding(0) var<uniform> u: Params;
@group(0) @binding(1) var img: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
@vertex fn vs(@location(0) p:vec3f,@location(1) n:vec3f,@location(2) uv:vec2f)->Out {
    let point=u.world*vec4f(p,1);
    return Out(u.vp*point,point.xyz,(u.normal*vec4f(n,0)).xyz,uv);
}
@fragment fn fs(i:Out,@builtin(front_facing) front:bool)->@location(0) vec4f {
    let tex=textureSample(img,smp,i.uv);
    let alpha=mix(tex.a*u.color.a,1.,u.material.w);
    if alpha<=0.001 || alpha<u.material.z {discard;}
    let base=pow(tex.rgb,vec3f(2.2))*u.color.rgb;
    let n=normalize(select(-i.normal,i.normal,front));
    let l=normalize(vec3f(0.5,0.85,0.65));
    let v=normalize(u.eye.xyz-i.pos);
    let h=normalize(l+v);
    let nl=max(dot(n,l),0.);
    let nv=max(dot(n,v),0.001);
    let nh=max(dot(n,h),0.);
    let a=max(u.material.y*u.material.y,0.015);
    let k=(a+1.)*(a+1.)/8.;
    let den=nh*nh*(a*a-1.)+1.;
    let distribution=a*a/(3.14159*den*den);
    let visibility=0.25/((nl*(1.-k)+k)*(nv*(1.-k)+k));
    let f0=mix(vec3f(0.04),base,u.material.x);
    let fresnel=f0+(vec3f(1)-f0)*pow(1.-clamp(dot(v,h),0.,1.),5.);
    let diffuse=(vec3f(1)-fresnel)*base*(1.-u.material.x);
    let color=base*0.26+nl*(diffuse+distribution*visibility*fresnel);
    return vec4f(pow(color,vec3f(1./2.2)),alpha);
}
