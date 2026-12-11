// The canvas view on the GPU: the pixels paint_core::render::render_region
// draws, whose module documentation defines them. Every mapping is
// View's integer arithmetic (crates/core/src/view.rs) restricted to
// non-negative offsets; texels are read with Load, never sampled.
//
// build.rs compiles each entry point with the Windows SDK's fxc into
// OUT_DIR; canvas_gpu.rs embeds the bytecode.

// Mirrors `Constants` in canvas_gpu.rs, register for register.
cbuffer Frame : register(b0)
{
    int2 origin;      // the image's top-left corner in the view (View::origin)
    int2 shown;       // the image's size on screen (View::image_screen_w, _h)
    uint2 image;      // the image's size in pixels
    float2 viewport;  // the view's size in pixels, for the marks
    uint zoom;        // percent
    uint cell;        // the checkerboard's cell side in screen pixels
    uint workspace;   // 0xAARRGGBB outside the image
    uint grid;        // non-zero: draw the pixel grid
    uint2 slice;      // the size of one slice of the image texture
    uint slices_x;    // slices per row of the image
    uint unused;
    uint2 checker;    // light, dark
    uint2 grid_color; // dark, light
};

// The image's 0xAARRGGBB values, cut into slices of `slice` texels, row
// after row of `slices_x`.
Texture2DArray<uint> img : register(t0);

uint texel(uint x, uint y)
{
    uint sx = x / slice.x;
    uint sy = y / slice.y;
    return img.Load(int4(x - sx * slice.x, y - sy * slice.y, sy * slices_x + sx, 0));
}

// View computes in 64 bits and shader model 4 has only 32. Each function
// below splits its argument so that the part multiplied by the large
// factor divides out exactly: d = q * zoom + r, or i = 100 * a + b. The
// remaining products stay under 32 bits for every offset that fits View's
// i32.

// View::offset_to_image, for d >= 0: (100d + 50) / zoom.
uint offset_to_image(uint d)
{
    uint q = d / zoom;
    return 100 * q + (100 * (d - q * zoom) + 50) / zoom;
}

// View::image_to_offset, for i >= 0: (2i * zoom + 99) / 200.
uint image_to_offset(uint i)
{
    uint a = i / 100;
    return a * zoom + (2 * (i - 100 * a) * zoom + 99) / 200;
}

// Below 100%: the first image pixel whose centre lies at or right of
// screen offset d, (200d + zoom - 1) / (2 zoom).
uint first_inside(uint d)
{
    uint q = d / zoom;
    return 100 * q + (200 * (d - q * zoom) + zoom - 1) / (2 * zoom);
}

// View::footprint for d >= 0, as image pixels a.x up to a.y, clipped to
// 0..n; empty when a.x >= a.y.
uint2 footprint(uint d, uint n)
{
    uint2 a;
    if (zoom >= 100)
    {
        a.x = offset_to_image(d);
        a.y = a.x + 1;
    }
    else
    {
        a.x = first_inside(d);
        a.y = first_inside(d + 1);
    }
    return uint2(a.x, min(a.y, n));
}

uint3 rgb(uint c)
{
    return uint3((c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF);
}

float4 as_float(uint3 c)
{
    return float4(float3(c) / 255.0, 1.0);
}

// One triangle covering the whole view.
float4 vs_full(uint v : SV_VertexID) : SV_Position
{
    return float4(v == 2 ? 3.0 : -1.0, v == 1 ? 3.0 : -1.0, 0.0, 1.0);
}

float4 ps_image(float4 pos : SV_Position) : SV_Target
{
    // The pixel's centre is at (x + 1/2, y + 1/2).
    int2 d = int2(pos.xy) - origin;
    if (any(d < 0) || any(d >= shown))
        return as_float(rgb(workspace));
    uint2 fx = footprint(d.x, image.x);
    uint2 fy = footprint(d.y, image.y);
    if (fx.x >= fx.y || fy.x >= fy.y)
        return as_float(rgb(workspace));

    // Sum over the footprint of the colour times alpha, and of alpha.
    uint4 sum = 0;
    [loop] for (uint y = fy.x; y < fy.y; y++)
    {
        [loop] for (uint x = fx.x; x < fx.y; x++)
        {
            uint p = texel(x, y);
            uint a = p >> 24;
            sum += uint4(rgb(p) * a, a);
        }
    }
    // Composed over the checkerboard and averaged, rounded half up.
    uint n = (fx.y - fx.x) * (fy.y - fy.x);
    uint3 k = rgb((((uint)d.x / cell + (uint)d.y / cell) & 1) != 0 ? checker.y : checker.x);
    uint3 c = (2 * (sum.rgb + k * (255 * n - sum.a)) + 255 * n) / (510 * n);

    if (grid != 0)
    {
        // How far the pixel is into its image pixel's cell.
        uint col = (uint)d.x - image_to_offset(fx.x);
        uint row = (uint)d.y - image_to_offset(fy.x);
        if (col == 0 || row == 0)
            c = rgb(((col + row) & 1) != 0 ? grid_color.y : grid_color.x);
    }
    return as_float(c);
}

struct Mark
{
    float4 pos : SV_Position;
    nointerpolation uint color : COLOR;
};

// Corner v of a rectangle of screen pixels, as a triangle strip:
// top-left, top-right, bottom-left, bottom-right.
Mark vs_mark(uint v : SV_VertexID, int4 rect : RECT, uint color : COLOR)
{
    float2 p = float2(rect.x + ((v & 1) != 0 ? rect.z : 0), rect.y + ((v & 2) != 0 ? rect.w : 0));
    Mark m;
    m.pos = float4(p.x * 2.0 / viewport.x - 1.0, 1.0 - p.y * 2.0 / viewport.y, 0.0, 1.0);
    m.color = color;
    return m;
}

// A solid mark's colour; an inverting mark is white, blended with the
// inverse of the colour under it.
float4 ps_mark(Mark m) : SV_Target
{
    return as_float(rgb(m.color));
}
