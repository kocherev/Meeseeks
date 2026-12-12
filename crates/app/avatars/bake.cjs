// Run only when regenerating the assets. The shipped app uses Rune's native decoder.
const fs = require("node:fs");
const path = require("node:path");
const { execFileSync } = require("node:child_process");
const { chromium } = require("playwright-core");
const chad = require("./chad.json");
const palette = {
  Red: "#e44c46", Orange: "#ff6a1a", Amber: "#f8a01c", Green: "#1fbf68",
  Teal: "#14b3a5", Blue: "#1f7cf2", Purple: "#8b5cf6", Pink: "#ec4899",
};
const finishes = ["Fluffy", "Flat", "Glass"];

async function setup(gallery) {
  const { avatarFrame, examples, stateDefinition, validateAvatar } = await import("/index.js");
  const { mountCanvas, paintCanvas, releaseCanvas } = await import("/dom/paint.js");
  const { fluffy } = await import("/dom/materials/fluffy.js");
  const { glass } = await import("/dom/materials/glass.js");
  const definitions = [gallery.chad, ...examples, ...gallery.extras];
  for (const definition of definitions) {
    const result = validateAvatar(definition);
    if (!result.ok) throw Error(result.errors.join(", "));
  }
  // A silent WebGL fallback would replace the selected material with flat artwork.
  const materials = { Flat: "flat" };
  for (const material of [fluffy, glass]) {
    materials[material.id[0].toUpperCase() + material.id.slice(1)] = {
      ...material,
      render(...args) {
        const rendered = material.render(...args);
        if (!rendered) throw Error("WebGL render failed for " + material.id);
        return rendered;
      },
    };
  }

  // A pair of soft catchlights follows the projected eyes on Chad's fuzzy finish.
  function glints(ctx, frame) {
    for (const {mark, matrix: [a, b, c, d, e, f]} of frame.shapes.filter(s => s.key.startsWith("eye-"))) {
      const cx = mark.x + mark.width / 2, cy = mark.y + mark.height / 2;
      const x = a*cx + c*cy + e - 1.5, y = b*cx + d*cy + f - 2;
      const light = ctx.createRadialGradient(x, y, 0, x, y, 2.1);
      light.addColorStop(0, "white");
      light.addColorStop(0.47, "#ffffffdf");
      light.addColorStop(1, "#ffffff00");
      ctx.fillStyle = light;
      ctx.fillRect(x - 2.5, y - 3, 6, 6);
    }
  }

  window.render = ({ id, finish, color, icon }) => {
    const size = icon ? 1024 : 192;
    const definition = definitions.find(d => d.id === id);
    const surface = mountCanvas(document.body, id, definition);
    const images = [];
    for (const expression of (icon ? ["idle"] : ["idle", "sleep", "think"])) {
      const state = { id: "snapshot", pose(ctx) {
        const pose = expression === "think" ? stateDefinition("thinking").pose(ctx) : ctx.base;
        // Rune owns movement. The header already communicates progress beside the face.
        const eyes = id === "chad" ? { squintL: 1, squintR: 1, blink: 0.31 } : {};
        return { ...pose, roll: 0, marks: [], ...eyes, ...(expression === "sleep" ? {blink: 1} : {}) };
      }};
      const frame = avatarFrame(definition, { color, state, reducedMotion: true });
      paintCanvas(surface, frame, size, frame.color, frame.ink, materials[finish]);
      const canvas = Object.assign(document.createElement("canvas"), { width: size, height: size });
      const ctx = canvas.getContext("2d", { alpha: !icon });
      if (icon) {
        const bg = ctx.createLinearGradient(0, 0, 0, size);
        bg.addColorStop(0, "#333339");
        bg.addColorStop(1, "#121214");
        ctx.fillStyle = bg;
        ctx.fillRect(0, 0, size, size);
      }
      ctx.drawImage(surface.canvas, surface.left, surface.top);
      if (id === "chad" && finish === "Fluffy" && expression !== "sleep") {
        ctx.scale(size / 100, size / 100);
        glints(ctx, frame);
      }
      images.push(canvas.toDataURL().split(",")[1]);
    }
    releaseCanvas(surface);
    return images;
  };
  return definitions.map(({ id, name }) => ({ id, name }));
}

function encode(dir, frames) {
  const [open, closed, thinking] = frames.map((b64, i) => {
    const file = path.join(dir, i + ".png");
    fs.writeFileSync(file, Buffer.from(b64, "base64"));
    return file;
  });
  const idle = path.join(dir, "idle.webp"), focus = path.join(dir, "focus.webp");
  execFileSync("img2webp", ["-loop", "0", "-sharp_yuv", "-lossy", "-q", "94",
    "-d", "4490", open, "-d", "110", closed, "-o", idle], { stdio: "pipe" });
  execFileSync("cwebp", ["-quiet", "-q", "94", "-sharp_yuv", thinking, "-o", focus]);
  return [fs.readFileSync(idle), fs.readFileSync(focus)];
}

function pack(images) {
  const offsets = Buffer.alloc((images.length + 1) * 4);
  let next = offsets.length;
  offsets.writeUInt32LE(next);
  images.forEach((image, i) => offsets.writeUInt32LE(next += image.length, (i + 1) * 4));
  return Buffer.concat([offsets, ...images]);
}

async function main() {
  const [gallery, group] = process.argv.slice(2);
  if (!["chad", "gallery"].includes(group)) throw Error("Run ./regenerate");
  const extras = fs.readdirSync(gallery).sort().filter(n => n.endsWith(".json") && n !== "colors.json")
    .map(n => JSON.parse(fs.readFileSync(path.join(gallery, n))));
  const dist = path.join(path.dirname(require.resolve("open-bot-avatar/package.json")), "dist");
  const digest = require("node:crypto").createHash("sha256").update(JSON.stringify(extras)).digest("hex");
  if (require("open-bot-avatar/package.json").version !== "0.5.2" ||
      digest !== "5de489b05d3afa71bd7577d2ec34bc6ef92eebabc4315374b8b8ca6ffabefdc3")
    throw Error("Use the pinned engine and gallery in README.md");
  const dir = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "avatar-"));
  // Keep the default face on its reference software renderer. Use Metal for the bulk gallery.
  const backend = group === "gallery" && process.platform === "darwin" ? "metal" : "swiftshader";
  const browser = await chromium.launch({
    executablePath: process.env.CHROME, chromiumSandbox: true, args: ["--use-angle=" + backend],
  });
  try {
    const page = await browser.newPage({ deviceScaleFactor: 1 });
    await page.route("**/*", route => {
      const url = new URL(route.request().url());
      if (url.host !== "avatar.invalid") return route.abort();
      if (url.pathname === "/") return route.fulfill({contentType: "text/html", body: "<!doctype html><body>"});
      if (!/^\/[a-z0-9_\-/]+\.js$/i.test(url.pathname)) return route.abort();
      return route.fulfill({contentType: "text/javascript", path: path.join(dist, url.pathname)});
    });
    await page.goto("http://avatar.invalid/");
    const entries = await page.evaluate(setup, { chad, extras });
    if (entries.length !== 24) throw Error("Unexpected catalog");
    const render = args => page.evaluate(options => window.render(options), args);
    for (const {id} of entries) {
      if ((group === "chad") !== (id === chad.id)) continue;
      const images = [];
      for (const finish of finishes) {
        for (const color of Object.values(palette)) {
          images.push(...encode(dir, await render({id, finish, color})));
        }
      }
      fs.writeFileSync(path.join(__dirname, id + ".pack"), pack(images));
      console.log(id);
      if (id === chad.id) {
        const [icon] = await render({id, finish: "Fluffy", color: palette.Red, icon: true});
        // Apple's icon catalog expects a PNG without an alpha channel.
        execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-threads", "1", "-i", "pipe:0",
          "-pix_fmt", "rgb24", "-frames:v", "1", "-threads", "1", "-compression_level", "9",
          "-y", path.join(__dirname, "../apple/Icon.png")], { input: Buffer.from(icon, "base64") });
      }
    }
    const table = (values, fn) => values.map(x => "    " + fn(x) + ",\n").join("");
    const catalog = "// Generated by bake.cjs.\n" +
      "pub const CHARACTERS: &[&str] = &[\n" + table(entries, x => JSON.stringify(x.name)) + "];\n" +
      "pub const MATERIALS: &[&str] = &[" + finishes.map(x => JSON.stringify(x)).join(", ") + "];\n" +
      "pub const COLORS: &[(&str, &str)] = &[\n" + table(Object.entries(palette), ([name, hex]) => '("' + name + '", "' + hex + '")') + "];\n" +
      "const PACKS: &[&[u8]] = &[\n" + table(entries, x => 'include_bytes!("' + x.id + '.pack")') + "];\n";
    fs.writeFileSync(path.join(__dirname, "catalog.rs"), catalog);
  } finally {
    await browser.close();
    fs.rmSync(dir, { recursive: true });
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
