struct Params {
    view: vec4f, // sin yaw, cos yaw, sin pitch, cos pitch
    dye: vec4f,
    info: vec4f, // coat pixels, shells, strand width, short brush
    rect: vec4f,
    root: vec4f,
    eyes: vec4f,
    span: vec4f,
    lids: vec4f,
    flags: vec4f, // pixel width, sRGB blending, flat finish, working sweep
    anchors: vec4f, // mouth and tuft depths, expression, overlay scale
    mouth: vec4f,
}
@group(0) @binding(0) var<uniform> params: Params;
const pivot = vec3f(50., 57.5, 0.);
const radius = 63.;
fn rotation() -> mat3x3f {
    let v = params.view;
    return mat3x3f(vec3f(v.y,v.x*v.z,-v.x*v.w), vec3f(0.,v.w,v.z), vec3f(v.x,-v.y*v.z,v.y*v.w));
}
@vertex fn fullscreen(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(f32((i<<1u)&2u),f32(i&2u))*2.-1.,0.,1.);
}
