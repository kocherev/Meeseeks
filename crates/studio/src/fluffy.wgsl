// Open Bot Avatar 0.5.2 fluffy/shaders.ts. The Studio hosts its eyes above the coat.
@group(0) @binding(1) var pile: texture_3d<f32>;
@group(0) @binding(2) var brush: sampler;
@group(0) @binding(3) var ramp: texture_2d<f32>;
@group(0) @binding(4) var linear: sampler;

struct Surface {
    @builtin(position) clip:vec4f,
    @location(0) normal:vec3f,
    @location(1) lean:vec3f,
    @location(2) pile:vec3f,
    @location(3) fiber:vec4f,
}

fn project(position:vec3f, normal:vec3f, seed:vec2f, vertex:u32, layer:f32) -> Surface {
    let view = rotation();
    let n = normalize(normal);
    var p = position;
    var root = position;
    var shading = normalize(n + .78 * (position-pivot)/vec3f(40.,34.5,25.));
    let wave = .21*sin(dot(position,vec3f(.11,.045,.08))) + .14*sin(.13*position.y-.07*position.z);
    let angle = .22 + .94*(view*shading).x + wave;
    let sweep = transpose(view)*vec3f(sin(angle),cos(angle),.18);
    let lean = sweep - n*dot(n,sweep);
    var tip = 0.;
    var across = 0.;
    if layer < 0. {
        tip = f32(vertex/2u)/3.;
        across = f32(vertex%2u)*2.-1.;
        let tangent = normalize(cross(n,select(vec3f(1,0,0),vec3f(0,1,0),abs(n.y)<.93)));
        let bitangent = cross(n,tangent);
        let flow = 2.3*sin(.24*p.x+.13*p.z+sin(.22*p.y))+1.3*sin(.32*p.y-.15*p.x);
        let a = flow+(seed.x-.5)*2.6;
        let comb = lean+.24*(tangent*cos(a)+bitangent*sin(a));
        let bend = cross(n,comb);
        let len = mix(1.6,3.8,seed.y);
        let direction = n*(.30+.18*tip)+comb*(.93-.12*tip)+bend*(seed.x-.5)*.45*tip;
        root += comb*(.7*len*tip);
        p += n*.52;
        let width = (.073+.11*seed.y)*params.info.z;
        p += .065*n+len*tip*direction;
        let screen = view*(direction+.06*comb);
        let axis = normalize(vec2f(-screen.y,screen.x)+vec2f(.0001,0));
        p += transpose(view)*vec3f(axis*across*width*(1.-.94*tip),0);
        shading = normalize(shading+.19*comb);
    } else {
        p += n*layer*1.10+lean*(1.05*layer);
    }
    let q = view*(p-pivot)/radius;
    return Surface(vec4f(q.x,-q.y,.5-.5*q.z,1.),view*shading,lean,root,vec4f(layer,tip,across,seed.x));
}
@vertex fn shell(@location(0) p:vec3f,@location(1) n:vec3f,@builtin(instance_index) i:u32)->Surface {
    return project(p,n,vec2f(.5),0u,f32(i)/params.info.y);
}
@vertex fn strand(@location(0) p:vec3f,@location(1) n:vec3f,@location(2) seed:vec2f,@builtin(vertex_index) i:u32)->Surface {
    return project(p,n,seed,i,-1.);
}

fn density(uv:vec3f)->f32 { return textureSample(pile,brush,uv).r; }
fn brushedHeight(s:Surface)->f32 {
    let uv = s.pile/15.;
    let step = s.lean*.019;
    var locks = 4.*density(uv);
    if params.info.w > 0. {
        locks += 5.*(density(uv+1.4*step)+density(uv-1.4*step));
        locks += density(uv+3.*step)+density(uv-3.*step);
    } else {
        for(var i=1; i<=3; i++){
            let delta = f32(i)*step;
            locks += (4.-f32(i))*(density(uv+delta)+density(uv-delta));
        }
    }
    return clamp(.5+1.65*(locks/16.-.5)+.16*(density(uv*.42)-.5),0.,1.);
}

@fragment fn fluffy(s:Surface)->@location(0) vec4f {
    let n = normalize(s.normal);
    let diffuse = dot(n,normalize(vec3f(-.52,-.83,.62)));
    let wrap = clamp((diffuse+.65)/1.65,0.,1.);
    let facing = clamp(.66+.34*diffuse,0.,1.);
    var level = .87+.13*wrap;
    var sheen = .014*wrap*wrap;
    var rim = 1.;
    let height = brushedHeight(s);
    let fill = .925+.075*smoothstep(.22,.81,height);
    let layer = s.fiber.x;
    if layer < 0. {
        let tip = s.fiber.y;
        let edge = min(1.,abs(s.fiber.z));
        let glint = smoothstep(.08,.82,tip)*(1.-.32*edge*edge);
        level *= .935+.11*s.fiber.w+.035*clamp(tip,0.,1.);
        sheen += (.012+.20*glint)*(.44+.56*s.fiber.w)*facing;
    } else {
        if layer > 0. && height < .21+.59*layer { discard; }
        level *= .895+.16*height+.035*layer;
        sheen += (.012+.13*smoothstep(.41,.86,height)+.022*layer)*facing;
        rim = .80+.34*layer;
    }
    let grazing = 1.-smoothstep(.09,.83,abs(n.z));
    let backlit = smoothstep(-.20,.79,dot(n.xy,vec2f(.66,-.75)));
    let light = sheen+.46*grazing*backlit*rim;
    let backing = level*fill;
    let exposure = backing*backing*(.72+.39*wrap)+1.45*light*fill;
    let base = textureSampleLevel(ramp,linear,vec2f(exposure/2.4,.5),0.);
    let color = params.dye.rgb;
    let value = max(color.r,max(color.g,color.b));
    let dye = color/max(value,.001);
    let weakest = min(dye.r,min(dye.g,dye.b));
    let scatter = (1.-dye)*(.09+.91*(dye-weakest))*clamp(1.85*light,0.,1.);
    let brightness = clamp(value*level+(.35+.65*value)*light,0.,1.);
    return vec4f(mix(base.rgb,(dye+scatter)*brightness*fill,base.a),1.);
}
