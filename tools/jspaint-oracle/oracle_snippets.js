// jspaint oracle for crates/core/src/brush.rs, run in the Browser pane
// (Chromium, WebGL through ANGLE on Direct3D 11) on the local jspaint
// clone served by `py -3 -m http.server 8765 --bind 127.0.0.1 --directory <jspaint>`,
// with `oracle_server.py 8766 <out-dir>` receiving the output files.
// Each block is pasted as one javascript_exec call on http://127.0.0.1:8765/;
// `digests.py <out-dir>` then prints the hashes brush.rs's tests pin.

// 1. Brushes: stamp_brush_canvas (alpha > 127) and
//    get_circumference_points_for_brush, sizes 1-100, 150, 200, 333, 500.
const m = await import('/src/image-manipulation.js');
function encodeSet(set, lo, hi){let s='';for(let y=lo;y<hi;y++){let x=lo;while(x<hi){if(!set.has(x+','+y)){x++;continue;}const a=x;while(x<hi&&set.has(x+','+y))x++;s+=y+','+a+','+x+';';}}return s;}
const shapes={circle:'Circle',square:'Square',reverse_diagonal:'ForwardDiagonal',diagonal:'BackDiagonal'};
const sizes=[];for(let i=1;i<=100;i++)sizes.push(i);sizes.push(150,200,333,500);
const out=[];
for(const [js,name] of Object.entries(shapes)){for(const size of sizes){
 const side=Math.ceil(size*2.2)+8; const c=document.createElement('canvas'); c.width=c.height=side; const ctx=c.getContext('2d');
 const cx=Math.floor(side/2), cy=cx; m.stamp_brush_canvas(ctx,cx,cy,js,size);
 const d=ctx.getImageData(0,0,side,side).data; const set=new Set();
 for(let y=0;y<side;y++)for(let x=0;x<side;x++){if(d[(y*side+x)*4+3]>127)set.add((x-cx)+','+(y-cy));}
 const pts=m.get_circumference_points_for_brush(js,size); const oset=new Set(pts.map(p=>p.x+','+p.y));
 out.push(name+' '+size+' runs '+encodeSet(set,-side,side));
 out.push(name+' '+size+' outline '+encodeSet(oset,-side,side));
}}
await fetch('http://127.0.0.1:8766/save?name=jspaint_brushes.txt',{method:'POST',body:out.join('\n')+'\n'});

// 2. Strokes through jspaint's own Brush, Pencil and Eraser tools.
const T = await import('/src/tools.js');
let s = 12345; const rnd = () => { s |= 0; s = s + 0x6D2B79F5 | 0; let t = Math.imul(s ^ s >>> 15, 1 | s); t = t + Math.imul(t ^ t >>> 7, 61 | t) ^ t; return ((t ^ t >>> 14) >>> 0) / 4294967296; };
const ri = (lo, hi) => lo + Math.floor(rnd() * (hi - lo));
function encodeMask(cv){const w=cv.width,h=cv.height,d=cv.ctx.getImageData(0,0,w,h).data;let out='';for(let y=0;y<h;y++){let x=0;while(x<w){if(d[(y*w+x)*4+3]<=127){x++;continue;}const a=x;while(x<w&&d[(y*w+x)*4+3]>127)x++;out+=y+','+a+','+x+';';}}return out;}
const brushT = T.tools.find(t=>t.id===T.TOOL_BRUSH), pencilT = T.tools.find(t=>t.id===T.TOOL_PENCIL), eraserT = T.tools.find(t=>t.id===T.TOOL_ERASER);
stroke_color = 'black'; button = 0;
const jobs = [];
for (const shape of ['circle','square','reverse_diagonal','diagonal']) { for (const size of [1,2,3,4,5,6,7,8,9,10,12,15,19,24,31]) jobs.push(['brush', shape, size]); }
for (let size = 1; size <= 12; size++) jobs.push(['pencil','circle',size]);
for (const size of [1,2,3,4,5,6,7,8,9,10,11,25]) jobs.push(['eraser','square',size]);
const lines = [];
for (const [kind, shape, size] of jobs) for (let rep = 0; rep < 6; rep++) {
  const n = ri(1, 7); const pts = [];
  for (let i = 0; i < n; i++) { const far = rnd() < 0.4; const prev = pts[pts.length-1]; pts.push(prev && !far ? {x: prev.x + ri(-4,5), y: prev.y + ri(-4,5)} : {x: ri(120, 280), y: ri(120, 280)}); }
  const tool = kind === 'brush' ? brushT : kind === 'pencil' ? pencilT : eraserT;
  if (kind === 'brush') { brush_shape = shape; brush_size = size; } else if (kind === 'pencil') { pencil_size = size; } else { eraser_size = size; }
  tool.mask_canvas = null; tool.pointerdown(main_ctx, pts[0].x, pts[0].y);
  for (let i = 0; i < pts.length; i++) { pointer_previous = pts[Math.max(0, i-1)]; pointer = pts[i]; tool.paint(main_ctx, pointer.x, pointer.y); }
  lines.push(kind+' '+shape+' '+size+' '+pts.map(p=>p.x+','+p.y).join(';')+' '+encodeMask(tool.mask_canvas));
  tool.mask_canvas = null;
}
await fetch('http://127.0.0.1:8766/save?name=jspaint_strokes.txt',{method:'POST',body:lines.join('\n')+'\n'});

// 3. Image > Flip/Rotate and Stretch/Skew through jspaint's own functions
//    on a picture whose pixel (x, y) is rgb(0x80, y, x), background green.
//    Each line: the case, the result's size, then two characters a pixel:
//    the source pixel's x and y in base 36, "--" for the background (or
//    transparent), "**" for anything else (an antialiased edge's blend).
//    Copied to crates/core/tests/jspaint_transforms.txt, which
//    checklist.rs `transforms_match_jspaint` reads.
const im = await import('/src/image-manipulation.js');
const TAU = 2 * Math.PI;
const cases = [];
for (const [w, h] of [[9, 7], [6, 11]]) {
  cases.push(['flip_horizontal', w, h], ['flip_vertical', w, h]);
  for (const deg of [90, -90, 180, 10, 30, 45, 60, 135, 200, -20, 333]) cases.push(['rotate', w, h, deg]);
}
cases.push(['rotate_transparent', 9, 7, 30]);
for (const [w, h] of [[9, 7], [13, 5]]) {
  for (const s of [[150, 100, 0, 0], [100, 250, 0, 0], [33, 67, 0, 0], [140, 100, 0, 0], [300, 200, 0, 0],
    [100, 100, 20, 0], [100, 100, 0, -35], [120, 80, 10, 15], [100, 100, 45, 0]]) cases.push(['stretch', w, h, ...s]);
}
const tok = (n) => n.toString(36);
const lines3 = [];
for (const c of cases) {
  const [kind, w, h] = c;
  transparency = kind === 'rotate_transparent';
  selected_colors.background = '#00ff00';
  main_canvas.width = w; main_canvas.height = h;
  const id = main_ctx.createImageData(w, h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const i = (y * w + x) * 4; id.data[i] = 0x80; id.data[i + 1] = y; id.data[i + 2] = x; id.data[i + 3] = 255;
  }
  main_ctx.putImageData(id, 0, 0);
  if (kind === 'flip_horizontal') im.flip_horizontal();
  else if (kind === 'flip_vertical') im.flip_vertical();
  else if (kind === 'stretch') im.stretch_and_skew(c[3] / 100, c[4] / 100, c[5] / 360 * TAU, c[6] / 360 * TAU);
  else im.rotate(c[3] / 360 * TAU);
  const W = main_canvas.width, H = main_canvas.height, d = main_ctx.getImageData(0, 0, W, H).data;
  let s = '';
  for (let i = 0; i < W * H; i++) {
    const [r, g, b, a] = [d[i * 4], d[i * 4 + 1], d[i * 4 + 2], d[i * 4 + 3]];
    if ((r === 0 && g === 255 && b === 0 && a === 255) || a === 0) s += '--';
    else if (r === 0x80 && a === 255 && g < h && b < w) s += tok(b) + tok(g);
    else s += '**';
  }
  lines3.push(c.join(' ') + ' ' + W + 'x' + H + ' ' + s);
}
transparency = false;
await fetch('http://127.0.0.1:8766/save?name=jspaint_transforms.txt', {method: 'POST', body: lines3.join('\n') + '\n'});
