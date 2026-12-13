fn pill(p:vec2f,half:vec2f)->f32{
    let radius=min(half.x,half.y);
    let d=abs(p)-half+radius;
    return length(max(d,vec2f(0)))+min(0.0,max(d.x,d.y))-radius;
}
fn aperture(p:vec2f,half:vec2f,wink:bool)->f32{
    if wink && half.x>half.y{
        let span=half.x-half.y;
        // Closest point on the quadratic wink stroke, including the round caps.
        let k=1.85/24.01;
        var x=clamp(p.x,-span,span);
        for(var i=0;i<3;i++){
            let dy=k*(span*span-x*x)-p.y;
            let slope=-2.*k*x;
            x=clamp(x-(x-p.x+dy*slope)/max(.1,1.+slope*slope-2.*k*dy),-span,span);
        }
        let y=k*(span*span-x*x);
        return length(p-vec2f(x,y))-half.y;
    }
    return pill(p,half);
}
fn smile(p:vec2f)->f32{
    let cp=array<vec2f,13>(
        vec2f(-6.4,-0.4),vec2f(-1.7,0.55),vec2f(2.1,-0.55),vec2f(5.25,-3.2),
        vec2f(7.75,-5.3),vec2f(7.25,-0.8),vec2f(4.55,1.5),
        vec2f(1.75,4.15),vec2f(-4.2,4.5),vec2f(-6.45,1.5),
        vec2f(-7.35,0.45),vec2f(-7.2,-0.55),vec2f(-6.4,-0.4));
    var a=cp[0];
    var dist=200.;
    var inside=false;
    for(var i=0;i<12;i+=3){
        for(var k=1;k<=9;k++){
            let t=f32(k)/9.;
            let s=1.-t;
            let b=s*s*s*cp[i]+3.*s*s*t*cp[i+1]+3.*s*t*t*cp[i+2]+t*t*t*cp[i+3];
            let e=b-a;
            let v=p-a;
            let off=v-e*clamp(dot(e,v)/dot(e,e),0.,1.);
            dist=min(dist,dot(off,off));
            if (a.y>p.y)!=(b.y>p.y) && (v.x*e.y<e.x*v.y)==(e.y>0.){inside=!inside;}
            a=b;
        }
    }
    return sqrt(dist)*select(1.,-1.,inside);
}

@group(0) @binding(1) var coat: texture_2d<f32>;
@group(0) @binding(2) var linear: sampler;
@group(0) @binding(3) var detail: texture_2d<f32>;
@group(0) @binding(4) var ivory: texture_2d<f32>;
@group(0) @binding(5) var crest: texture_2d<f32>;

struct Quad {
    @builtin(position) clip:vec4f,
    @location(0) uv:vec2f,
}
@vertex fn portrait(@builtin(vertex_index) i:u32)->Quad {
    let uv = array<vec2f,6>(vec2f(0,0),vec2f(1,0),vec2f(1,1),vec2f(0,0),vec2f(1,1),vec2f(0,1))[i];
    let screen = params.rect.xy + uv*params.rect.zw;
    return Quad(vec4f(screen*vec2f(2,-2)+vec2f(-1,1),0.,1.),uv);
}
fn over(base:vec4f,fg:vec4f)->vec4f { return base*(1.-fg.a)+fg; }
fn plane(p:vec2f,z:f32)->vec2f {
    let v = params.view;
    let x = (p.x-z*v.x)/v.y;
    return vec2f(x,(p.y-v.z*(v.x*x-v.y*z))/v.w);
}
fn unroll(p:vec2f,a:f32)->vec2f {
    return mat2x2f(cos(a),-sin(a),sin(a),cos(a))*p;
}
fn gradient(a:vec4f,b:vec4f,c:vec4f,stop:f32,t:f32)->vec4f {
    let f = clamp(t,0.,1.);
    return select(mix(b,c,(f-stop)/(1.-stop)),mix(a,b,f/stop),f<stop)/255.;
}

// The crest is drawn at 12 texels per unit. Average the solid lobes over
// the output pixel so the tips stay smooth as the head moves.
fn flatCrest(uv:vec2f,px:f32)->f32 {
    if any(uv<vec2f(0.)) || any(uv>vec2f(1.)) { return 0.; }
    let step = px/vec2f(32.,25.)/3.;
    var alpha = 0.;
    for(var y=-1; y<=1; y++){
        for(var x=-1; x<=1; x++){
            let a = textureSampleLevel(crest,linear,uv+vec2f(f32(x),f32(y))*step,0.).a;
            alpha += smoothstep(.65,.98,a);
        }
    }
    return alpha/9.;
}
fn finish(p:vec2f,uv:vec2f,fur:bool,px:f32)->vec4f {
    let v = params.view;
    if fur {
        let base = textureSampleLevel(coat,linear,uv,0.);
        let relative = p-(rotation()*vec3f(0.,-32.5,13.)).xy;
        let shadow = length(unroll(relative,v.x*.36)/vec2f(8.,8.*(.46-.2*v.z)));
        let tint = gradient(vec4f(18,22,45,204),vec4f(24,32,57,114),vec4f(24,38,84,0),.5,shadow);
        let tuft = textureSampleLevel(detail,linear,(relative+vec2f(22,26))/vec2f(44,36),0.);
        return over(over(base,vec4f(tint.rgb*tint.a,tint.a)),tuft);
    }
    let a = textureSampleLevel(detail,linear,uv,0.).r;
    let local = plane(p,params.anchors.y)+vec2f(0.,31.);
    let crestUV = (local+vec2f(16.,20.))/vec2f(32.,25.);
    if params.flags.z>0. {
        let tuft = flatCrest(crestUV,px);
        return over(vec4f(params.dye.rgb*a,a),vec4f(vec3f(1.,.42,.08)*tuft,tuft));
    }
    let hair = textureSampleLevel(crest,linear,crestUV,0.);
    let base = textureSampleLevel(coat,linear,uv,0.);
    let blue = params.dye.a>0.;
    let t = (p.y+37.5)/72.;
    let tint = select(
        gradient(vec4f(255,255,251,82),vec4f(0,0,0,12),vec4f(35,4,61,145),.55,t),
        gradient(vec4f(2,223,255,192),vec4f(0,68,255,68),vec4f(0,0,191,233),.55,t),blue);
    var col = mix(params.dye.rgb,tint.rgb,tint.a);
    col = col*(1.-.42*base.a)+.42*base.rgb;
    let q = (p-vec2f(0.,.5))/vec2f(40.-6.*v.x*v.x,34.5-2.*v.z*v.z);
    let r = (length(q)-.64)/.36;
    let rim = select(
        gradient(vec4f(115,255,255,0),vec4f(255,255,255,99),vec4f(255,255,255,243),.8,r),
        gradient(vec4f(115,255,255,0),vec4f(0,253,255,69),vec4f(57,255,255,222),.8,r),blue);
    col = mix(col,rim.rgb,rim.a);
    let shine = unroll(q-vec2f(-.53+.15*v.x,-.71-.1*v.z),-.52+.15*v.x)/vec2f(.39,.098);
    col = mix(col,vec3f(1.),196./255.*max(0.,1.-length(shine)));
    return over(vec4f(col*a,a),hair);
}

fn coverage(distance:f32,px:f32)->f32 {
    return clamp(.5-distance/px,0.,1.);
}

// Discriminants of Mode in Studio.
const SLEEP = 2u;
const WORK = 4u;
const VIEW = 5u;
const REPLY = 6u;
const CONCERN = 7u;

fn oval(p:vec2f, radii:vec2f)->f32 {
    return (length(p/radii)-1.)*min(radii.x,radii.y);
}

fn paint(base:vec4f,color:vec3f,d:f32,px:f32)->vec4f {
    let a = coverage(d,px);
    return over(base,vec4f(color*a,a));
}

fn expression(p:vec2f,base:vec4f,px:f32)->vec4f {
    let spec = params.mouth;
    let q = plane(p,params.anchors.x)-vec2f(0.,14.6);
    if abs(q.x)>spec.x+px || abs(q.y)>11. { return base; }
    let x = clamp(q.x/spec.x,-1.,1.);
    let y = q.y+spec.z*(x*x-.35)-spec.w*x;
    let ink = vec3f(.025,.075,.165);
    var c = base;
    if spec.y<2. {
        return paint(c,ink,pill(vec2f(q.x,y),spec.xy),px);
    }
    let d = oval(vec2f(q.x,y),spec.xy);
    let tongue = oval(vec2f(q.x-1.,y-spec.y),vec2f(spec.x*.74,spec.y*.62));
    let color = mix(vec3f(.17,.045,.115),vec3f(1.,.49,.5),coverage(tongue,px));
    return paint(c,mix(color,ink,coverage(-d-1.15,px)),d,px);
}

fn brows(p:vec2f,base:vec4f,mode:u32,px:f32)->vec4f {
    let q = plane(p,26.65);
    let side = vec2f(abs(q.x),q.y);
    var c = base;
    if mode==CONCERN || mode==VIEW {
        let slope = select(.46,.13,mode==VIEW);
        let lift = select(0.,2.4,mode==VIEW && q.x<0.);
        let b = unroll(side-vec2f(9.,-16.-lift),slope);
        let arch = pill(vec2f(b.x,b.y-.037*b.x*b.x),vec2f(5.6,1.25));
        let a = .79*coverage(arch,px);
        c = over(c,vec4f(vec3f(.025,.08,.15)*a,a));
    }
    return c;
}

fn eye(p:vec2f,side:u32,fur:bool,px:f32,under:vec4f)->vec4f {
    let v = params.view;
    let a = params.eyes;
    let b = params.span;
    let d = p-a.xy-(f32(side)*2.-1.)*vec2f(a.z,7.*a.w);
    let x = d.x/b.x;
    let q = vec2f(x,(d.y-a.w*x)/b.y);
    if abs(x)>10. || abs(q.y)>15. { return under; }
    let short = side==0u && params.lids.w>0.;
    let mode = u32(params.anchors.z);
    var h = select(10.5,7.75,short);
    if mode==WORK { h = 8.9; }
    if mode==REPLY { h = 7.45; }
    let closed = b[side+2u];
    let wink = params.lids[side]>0. || mode==SLEEP;
    let extent = vec2f(6.15+.8*(1.-closed)*(1.-closed),mix(h+1.,1.25,closed));
    let lid = q-vec2f(0.,closed*select(h*.31,.6,wink));
    let cut = aperture(lid,extent,wink);
    let offset = vec2f(.2-1.1*v.x,1.30+.5*v.z);
    let shadowDistance = max(aperture(lid-offset,extent,wink),pill(q-offset,vec2f(6.15,h)));
    let shade = select(vec4f(0,25,101,133),vec4f(0,23,53,153),fur)/255.;
    let opacity = shade.a*(1.-smoothstep(-2.1,2.1,shadowDistance));
    let bg = over(under,vec4f(shade.rgb*opacity,opacity));
    let tile = vec2f(select(f32(side),2.,short),select(0.,1.,fur));
    let uv = (tile+clamp(q/vec2f(16.,24.)+.5,vec2f(0.),vec2f(1.)))/vec2f(3.,2.);
    let tex = textureSampleLevel(ivory,linear,uv,0.);
    var color = tex.rgb/max(.001,tex.a);
    let rim = select(smoothstep(.16,1.,lid.y/extent.y),1.-coverage(aperture(lid+vec2f(0.,.18),extent-.19,true),px),wink && extent.x>extent.y);
    color = mix(color,vec3f(121,89,51)/255.,rim*pow(closed,4.)*.314);
    let turn = abs(v.x)*(1.-.65*closed);
    let u = clamp(.5+sign(v.x)*x/12.3,0.,1.);
    let edge = select(gradient(vec4f(152,104,69,5),vec4f(255,255,255,39),vec4f(255,255,255,0),.5625,(u-.36)/.64),
        mix(vec4f(120,92,72,90),vec4f(152,104,69,5),u/.36)/255.,u<.36);
    color = mix(color,edge.rgb,turn*edge.a);
    let alpha = tex.a*coverage(cut,px);
    return over(bg,vec4f(color*alpha,alpha));
}

fn sampleFace(uvScreen:vec2f,pixelWidth:f32)->vec4f {
    let root = params.root;
    let overlay = params.anchors.w>0.;
    let scale = select(1.,params.anchors.w,overlay);
    let px = pixelWidth/scale;
    let rel = (uvScreen*100.-root.xy)/scale;
    let mode = u32(params.anchors.z);
    let p = vec2f(rel.x*root.w+rel.y*root.z,rel.y*root.w-rel.x*root.z);
    let uv = p/126.+.5;
    let fur = params.lids.z>0.;

    var c = vec4f(0.);
    if !overlay {
        c = finish(p,uv,fur,px);
    }
    let focus = params.lids.w>0.;
    let m = (plane(p,params.anchors.x)-vec2f(3.65,select(13.41,12.61,focus)))/select(vec2f(1.),vec2f(.72,.7),focus);
    c = brows(p,c,mode,px);
    if params.mouth.x>0. {
        c = expression(p,c,px);
    } else if abs(m.x)<10. && abs(m.y)<7. {
        var ink = vec3f(4,16,50)/255.;
        if fur {
            let a = .57*(1.-smoothstep(-1.2,1.2,smile(m+vec2f(0.,.4))));
            c = over(c,vec4f(vec3f(0,21,59)/255.*a,a));
            ink = mix(vec3f(2,13,41),vec3f(7,32,75),clamp((m.y+1.)/5.,0.,1.))/255.;
        }
        c = paint(c,ink,smile(m),px);
    }
    c = eye(p,0u,fur,px,c);
    c = eye(p,1u,fur,px,c);
    return c;
}

// A pair of trailing strokes skims the lower arc of the portrait. Leave room
// for the mouth on low faces such as Sprout and the Watering Can.
fn ribbon(uv:vec2f,base:vec4f,t:f32,px:f32)->vec4f {
    let scale = select(1.,params.anchors.w,params.anchors.w>0.);
    let y = clamp(params.root.y+26.5*scale,78.,89.);
    let p = uv*100.-vec2f(50.,y);
    if p.y < -33. || p.y > 10. { return base; }
    let head = mix(-46.,106.,t);
    var c = base;
    for(var i=0; i<2; i++) {
        let lane = f32(i);
        let end = head-10.*lane;
        let q = p-vec2f(0.,4.2*lane);
        let slope = -.019*q.x-.1;
        let x = q.x+(q.y+.0095*q.x*q.x+.1*q.x)*slope/(1.+slope*slope);
        let u = clamp(x,end-46.,end);
        let a = (u-end+46.)/46.;
        let d = length(q-vec2f(u,-.0095*u*u-.1*u));
        let opacity = 1.-smoothstep(35.,45.,abs(u));
        let glint = mix(vec3f(.27,.71,1.),vec3f(.82,1.,1.),a);
        let trail = mix(vec3f(.22,.16,.94),vec3f(.12,.88,1.),a);
        let color = select(glint,mix(trail,params.dye.rgb,.26),i==1);
        let alpha = opacity*coverage(d-mix(.7,2.55,a),px);
        c = over(c,vec4f(color*alpha,alpha));
    }
    return c;
}

// Studio draws small previews from a canvas at least 96 pixels wide.
@fragment fn face(input:Quad)->@location(0) vec4f {
    let px = params.flags.x;
    var c = vec4f(0.);
    if px>100./96. {
        let n = select(2,3,px>2.);
        for(var y=0; y<n; y++){
            for(var x=0; x<n; x++){
                let offset = (vec2f(f32(x),f32(y))+.5)/f32(n)-.5;
                c += sampleFace(input.uv+offset*px/100.,100./96.);
            }
        }
        c /= f32(n*n);
    } else {
        c = sampleFace(input.uv,px);
    }
    if params.flags.w>0. {
        c = ribbon(input.uv,c,params.flags.w,px);
    }
    if params.flags.y==0. {
        let rgb = c.rgb/max(.0001,c.a);
        c = vec4f(select(pow((rgb+.055)/1.055,vec3f(2.4)),rgb/12.92,rgb<=vec3f(.04045))*c.a,c.a);
    }
    return c;
}
