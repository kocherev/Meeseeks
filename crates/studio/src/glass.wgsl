// Open Bot Avatar 0.5.2 glass/shaders.ts, for an inflated body with no sockets.
@group(0) @binding(1) var volumeField: texture_3d<f32>;
@group(0) @binding(2) var linear: sampler;
const IOR = 1.5;
const F0 = .04;
const halfDepth = 26.;
const bottomY = 92.;
fn steps() -> vec2f {
  return vec2f(89.,30.5)/(vec2f(textureDimensions(volumeField).xz)-vec2f(1.,2.));
}

fn mapSDF(p: vec3f) -> f32 {
  let voxelStep = steps();
  let boxMin = vec3f(5.5,13.,-voxelStep.y);
  let boxSpan = vec3f(89.,89.,30.5+voxelStep.y);

  let q = vec3f(p.x, p.y, abs(p.z));
  let boxMax = boxMin + boxSpan;
  let cl = clamp(q, boxMin, boxMax);
  let outVec = q - cl;
  let outDist = length(outVec);

  let texSize = vec3f(textureDimensions(volumeField));
  let norm = (cl - boxMin) / boxSpan;
  let uvw = (norm * (texSize - 1.0) + 0.5) / texSize;
  let sdInsidePos = textureSampleLevel(volumeField, linear, uvw, 0.).r;

  if (outDist > 0.0001) {
    return max(-sdInsidePos, 0.0) + outDist;
  }
  return -sdInsidePos;
}

fn calcNormalStride(p: vec3f, mult: f32) -> vec3f {

  let voxelStep = steps();
  let hx = voxelStep.x * mult;
  let hz = voxelStep.y * mult;
  let g = vec3f(
    (mapSDF(p + vec3f(hx, 0., 0.)) - mapSDF(p - vec3f(hx, 0., 0.))) / hx,
    (mapSDF(p + vec3f(0., hx, 0.)) - mapSDF(p - vec3f(0., hx, 0.))) / hx,
    (mapSDF(p + vec3f(0., 0., hz)) - mapSDF(p - vec3f(0., 0., hz))) / hz
  );
  let len = length(g);
  return select(vec3f(0.0, 0.0, 1.0), g / len, len > 1e-5);
}

fn calcNormal(p: vec3f) -> vec3f {
  return calcNormalStride(p, 0.90);
}

fn softbox(dir: vec3f, center: vec3f, halfSize: vec2f, softness: f32, tilt: f32) -> f32 {
  let c = normalize(center);
  let f = dot(dir, c);
  if (f <= 0.05) { return 0.0; }
  let up = select(vec3f(1., 0., 0.), vec3f(0., -1., 0.), abs(c.y) < 0.92);
  let u = normalize(cross(up, c));
  let v = cross(c, u);
  var proj = vec2f(dot(dir, u), dot(dir, v)) / max(f, 0.25);
  let ct = cos(tilt); let st = sin(tilt);
  proj = mat2x2f(ct, -st, st, ct) * proj;
  let q = abs(proj) - halfSize;
  let dist = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0);
  return 1.0 - smoothstep(-softness, softness, dist);
}

fn fresnelSchlick(cosTheta: f32) -> f32 {
  return F0 + (1.0 - F0) * pow(clamp(1.0 - cosTheta, 0.0, 1.0), 5.0);
}

fn sampleOuterStudio(dirS: vec3f, jewelTint: vec3f) -> vec3f {
  let d = normalize(dirS);

  let upFade = (1.0 - smoothstep(-0.9, 0.9, d.y));
  let baseRoom = mix(vec3f(0.020), jewelTint * 0.14, 0.42) * (0.65 + 0.55 * upFade);
  let floorBounce = pow(clamp(d.y, 0.0, 1.0), 2.2);
  var col = baseRoom + jewelTint * (0.42 * floorBounce);

  let keyMain = softbox(d, vec3f(-0.60, -0.74, -0.30), vec2f(0.70, 0.155), 0.090, -0.52);
  let keyRim = softbox(d, vec3f(-0.24, -0.76, -0.60), vec2f(0.70, 0.095), 0.075, -0.22);
  let leftShoulder = softbox(d, vec3f(-0.94, -0.06, -0.32), vec2f(0.105, 0.28), 0.078,  0.05);
  let leftHip = softbox(d, vec3f(-0.88,  0.42, -0.24), vec2f(0.095, 0.18), 0.085, -0.18);
  let rightDome = softbox(d, vec3f( 0.56, -0.70, -0.44), vec2f(0.46, 0.085), 0.080,  0.42);
  let rightStrip = softbox(d, vec3f( 0.84, -0.18, -0.50), vec2f(0.095, 0.52), 0.080,  0.14);

  let sideGlow = pow(clamp(1.0 - abs(d.z), 0.0, 1.0), 1.8) * (0.55 + 0.45 * (1.0 - smoothstep(-0.7, 0.6, d.y)));
  col += vec3f(1.0) * (keyMain * 13.0 + keyRim * 8.0 + leftShoulder * 7.0 + leftHip * 4.5 + rightDome * 7.2 + rightStrip * 7.8);
  col += mix(jewelTint, vec3f(0.95, 1.0, 1.0), 0.48) * (sideGlow * 1.15);

  return col;
}

fn sampleInternalStudio(posS: vec3f, dirS: vec3f, jewelTint: vec3f, isTIR: f32) -> vec3f {
  let d = normalize(dirS);

  let upFade = (1.0 - smoothstep(-1.0, 1.0, d.y));
  var col = mix(vec3f(0.022), jewelTint * 0.22, 0.55) * (0.65 + 0.50 * upFade);

  let floorRelY = (bottomY - pivot.y) + 2.8;
  if (d.y > -0.05) {
    let dySafe = max(d.y, 0.08);
    let tFloor = clamp((floorRelY - posS.y) / dySafe, 0.0, 260.0);
    let fp = posS + d * tFloor;
    let r2 = dot(fp.xz, fp.xz) / (radius * radius * 0.60);
    let causticPool = exp(-r2 * 0.85);
    let hotCore = exp(-r2 * 2.4);
    let floorFade = smoothstep(-0.05, 0.42, d.y);
    col += jewelTint * (1.05 * causticPool + 0.48 * hotCore) * floorFade;
  }

  let upperLeft = pow(max(0.0, dot(d, normalize(vec3f(-0.55, -0.72, -0.42)))), 3.2);
  let rightRim = pow(max(0.0, dot(d, normalize(vec3f( 0.82, -0.25, -0.52)))), 3.6);
  let leftRim = pow(max(0.0, dot(d, normalize(vec3f(-0.88,  0.12, -0.46)))), 3.4);
  let topGlow = pow(max(0.0, dot(d, normalize(vec3f( 0.05, -0.92, -0.38)))), 3.0);

  let tirBoost = mix(0.92, 1.22, isTIR);
  col += mix(jewelTint, vec3f(1.0), 0.52) * (upperLeft * 1.45 + rightRim * 1.15 + leftRim * 1.05 + topGlow * 1.10) * tirBoost;

  return col;
}

fn traceRay(screenXY: vec2f, invView: mat3x3f, jewelTint: vec3f, absorbSigma: vec3f) -> vec4f {
  let view = rotation();
  let rdS = vec3f(0.0, 0.0, -1.0);
  let roS = vec3f(screenXY, radius * 1.25);
  let ro = pivot + invView * roS;
  let rd = invView * rdS;

  let oc = ro - pivot;
  let b = dot(oc, rd);
  let c = dot(oc, oc) - radius * radius;
  let disc = b * b - c;
  if (disc < 0.0) { return vec4f(0.0); }

  let tMin = max(0.0, -b - sqrt(disc));
  let tMax = -b + sqrt(disc);
  var t = tMin;
  var tPrev = tMin;
  var hit = false;

  for (var i = 0; i < 64; i++) {
    let d = mapSDF(ro + rd * t);
    if (d <= 0.004) {
      if (d <= 0.0) {
        hit = true;
        break;
      }
      let tProbe = min(tMax, t + 0.06);
      if (mapSDF(ro + rd * tProbe) <= 0.0) {
        tPrev = t;
        t = tProbe;
        hit = true;
        break;
      }
    }
    tPrev = t;
    t += max(d * 0.82, 0.08);
    if (t > tMax) { break; }
  }
  if (!hit) { return vec4f(0.0); }

  var lo = tPrev; var hi = t;
  for (var i = 0; i < 6; i++) {
    let mid = 0.5 * (lo + hi);
    if (mapSDF(ro + rd * mid) <= 0.0) { hi = mid; }
    else { lo = mid; }
  }
  t = hi;

  let p1 = ro + rd * t;
  let n1 = calcNormal(p1);
  let n1S = normalize(view * n1);
  let p1S = view * (p1 - pivot);
  let cos1 = clamp(dot(-rd, n1), 0.0, 1.0);
  let F1 = fresnelSchlick(cos1);

  let reflDirS = reflect(rdS, n1S);
  let extRefl = sampleOuterStudio(reflDirS, jewelTint);
  var accum = extRefl * F1;

  let rayPos = p1 - n1 * 0.05;
  var rayDir = refract(rd, n1, 1.0 / IOR);
  let weight = 1.0 - F1;
  var directTrans = 0.0;
  var tirEnergy = 0.0;

  if (length(rayDir) < 0.001) {
    rayDir = reflect(rd, n1);
    accum += sampleOuterStudio(view * rayDir, jewelTint) * weight;
  } else {
    rayDir = normalize(rayDir);
    let pStart = rayPos + rayDir * 0.05;

    if (mapSDF(pStart) > 0.0) {
      let exitDirS = normalize(view * rayDir);
      let envOut = sampleInternalStudio(p1S, exitDirS, jewelTint, 0.0);
      accum += envOut * weight;
      directTrans = weight * (1.0 - smoothstep(-0.70, 0.10, exitDirS.z));
    } else {
      var s = 0.0;
      var sPrev = 0.0;
      let maxDist = max(halfDepth * 4.5, radius * 2.4);
      var exited = false;

      for (var stepIdx = 0; stepIdx < 64; stepIdx++) {
        let q = pStart + rayDir * s;
        let d = mapSDF(q);
        if (d > 0.0) {
          exited = true;
          break;
        }
        sPrev = s;
        s += max(-d * 0.82, 0.12);
        if (s > maxDist) { break; }
      }

      if (exited) {
        var lo = sPrev; var hi = s;
        for (var bStep = 0; bStep < 5; bStep++) {
          let mid = 0.5 * (lo + hi);
          if (mapSDF(pStart + rayDir * mid) > 0.0) { hi = mid; }
          else { lo = mid; }
        }
        s = hi;
      }

      let totalPath = s + 0.06;
      let pExit = pStart + rayDir * s;
      let pExitS = view * (pExit - pivot);

      let refScale = max(halfDepth * 2.2, 14.0);
      let opticalDist = totalPath / (refScale + totalPath * 0.30);
      let beer = exp(-absorbSigma * opticalDist);

      if (!exited) {
        let exitDirS = normalize(view * rayDir);
        accum += sampleInternalStudio(pExitS, exitDirS, jewelTint, 0.0) * beer * weight;
        directTrans = weight * (1.0 - smoothstep(-0.70, 0.10, exitDirS.z));
      } else {
        let nOut = calcNormalStride(pExit, 1.15);
        let nIn = -nOut;
        let reflDir = normalize(reflect(rayDir, nIn));
        let reflEnv = sampleInternalStudio(pExitS, view * reflDir, jewelTint, 1.0);
        let beerTIR = exp(-absorbSigma * (opticalDist * 1.22));

        var exitDir = refract(rayDir, nIn, IOR);
        if (length(exitDir) < 0.001) {
          tirEnergy = weight * 0.65;
          accum += reflEnv * beerTIR * weight;
        } else {
          exitDir = normalize(exitDir);
          let cosTrans = clamp(dot(exitDir, nOut), 0.0, 1.0);
          let F_exit = fresnelSchlick(cosTrans);

          let exitDirS = normalize(view * exitDir);
          let envOut = sampleInternalStudio(pExitS, exitDirS, jewelTint, 0.0);
          let exitWeight = weight * (1.0 - F_exit);
          let reflWeight = weight * F_exit;

          accum += envOut * beer * exitWeight + reflEnv * beerTIR * reflWeight;
          directTrans = exitWeight * (1.0 - smoothstep(-0.70, 0.10, exitDirS.z));
          tirEnergy = reflWeight * 0.65;
        }
      }
    }
  }

  let peak = max(accum.r, max(accum.g, accum.b));
  var col = accum;
  if (peak > 0.0001) {
    let mapped = peak / (1.0 + peak * 0.48);
    col = accum * (mapped / peak);
    let whiteRoll = smoothstep(2.2, 5.2, peak);
    col = mix(col, vec3f(mapped), whiteRoll * 0.80);
  }

  let lum = max(col.r, max(col.g, col.b));
  let edgeTransparency = mix(0.36, 0.68, pow(1.0 - cos1, 1.55));
  let alpha = clamp(
    edgeTransparency
    - 0.12 * clamp(directTrans, 0.0, 1.0)
    + 0.52 * smoothstep(0.16, 0.90, lum)
    + 0.16 * clamp(tirEnergy, 0.0, 1.0),
    0.28,
    0.98
  );

  col = pow(clamp(col, vec3f(0.0), vec3f(1.0)), vec3f(1.0 / 2.2));
  return vec4f(col * alpha, alpha);
}

@fragment fn glass(@builtin(position) p: vec4f) -> @location(0) vec4f {
  let pixelSize = 126./params.info.x;
  let screenXY = p.xy * pixelSize - radius;
  let invView = transpose(rotation());
  let color = params.dye.rgb;
  let maxC = max(color.r, max(color.g, color.b));
  let minC = min(color.r, min(color.g, color.b));
  let sat = select(0.0, (maxC - minC) / maxC, maxC > 0.001);
  let pureHue = select(vec3f(0.88, 0.94, 0.97), (color / maxC), maxC > 0.05);
  let jewelTint = mix(vec3f(0.88, 0.94, 0.97), pureHue, clamp(sat * 1.08, 0.0, 1.0));
  let transColor = mix(vec3f(0.97), jewelTint, clamp(sat * 0.88, 0.0, 1.0));
  let absorbSigma = -log(max(transColor, vec3f(0.12))) * 0.62 + vec3f(0.08);

  let probePos = pivot + invView * vec3f(screenXY, 0.0);
  let edgeDist = abs(mapSDF(probePos));

  if (pixelSize < 0.85 && edgeDist < max(2.2, pixelSize * 3.0)) {
    let o1 = vec2f( 0.375,  0.125) * pixelSize;
    let o2 = vec2f(-0.125,  0.375) * pixelSize;
    let o3 = vec2f(-0.375, -0.125) * pixelSize;
    let o4 = vec2f( 0.125, -0.375) * pixelSize;
    return 0.25 * (
      traceRay(screenXY + o1, invView, jewelTint, absorbSigma) +
      traceRay(screenXY + o2, invView, jewelTint, absorbSigma) +
      traceRay(screenXY + o3, invView, jewelTint, absorbSigma) +
      traceRay(screenXY + o4, invView, jewelTint, absorbSigma)
    );
  } else {
    return traceRay(screenXY, invView, jewelTint, absorbSigma);
  }
}
