// Runs jspaint's UPNG.quantize (lib/UPNG.js) on the images
// crates/core/src/quantize.rs's `matches_upng_js` test builds, and prints
// the digests that test pins. UPNG seeds its power iteration with
// Math.random(); this script replaces it with quantize.rs's fixed START
// vector, so the two must agree exactly.
//
//   node quantize.js "<jspaint clone>\lib\UPNG.js"

const fs = require("fs");
const vm = require("vm");

const START = [0.5, 0.6, 0.7, 0.8];
let next = 0;
const sandbox = {
	Math: Object.create(Math, {
		random: { value: () => START[next++ % 4] },
	}),
	Uint8Array, Uint32Array, Float32Array, Float64Array, ArrayBuffer, DataView,
};
vm.createContext(sandbox);
vm.runInContext(fs.readFileSync(process.argv[2], "utf8") + "\nthis.UPNG = UPNG;", sandbox);
const UPNG = sandbox.UPNG;

// quantize.rs's `field`.
function field(w, h) {
	const out = new Uint8Array(w * h * 4);
	let i = 0;
	for (let y = 0; y < h; y++) {
		for (let x = 0; x < w; x++) {
			const r = Math.floor(x * 255 / (w - 1));
			const g = Math.floor(y * 255 / (h - 1));
			const b = (x * 7 + y * 13) % 256;
			const a = Math.floor(y / 8) % 4 === 3 ? 128 + (x % 64) : 255;
			out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = a;
		}
	}
	return out;
}

// FNV-1a over the palette's RGBA bytes, then the indices.
function digest(plte, inds) {
	let h = 0x811c9dc5;
	const eat = (b) => { h ^= b; h = Math.imul(h, 0x01000193) >>> 0; };
	for (const leaf of plte) {
		for (const c of leaf.est.q) eat(Math.round(c * 255));
	}
	for (const i of inds) eat(i);
	return h >>> 0;
}

for (const [w, h, ps] of [[97, 61, 2], [97, 61, 16], [97, 61, 256], [300, 200, 256]]) {
	next = 0;
	const res = UPNG.quantize(field(w, h).buffer, ps);
	console.log(`${w}x${h} to ${ps}: 0x${digest(res.plte, res.inds).toString(16).padStart(8, "0")} (${res.plte.length} colours)`);
}
