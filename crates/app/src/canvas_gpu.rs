//! The canvas view drawn by the GPU: pixel for pixel what
//! `paint_core::render::render_region` draws, whose module documentation
//! defines it.
//!
//! A frame is two passes into a view-sized render target. The first
//! covers the view with `canvas.hlsl`'s `ps_image`, which maps each screen
//! pixel to image pixels with `View`'s integer arithmetic and reads them
//! with `Load`; the box filter, the checkerboard and the grid happen there.
//! The second draws the marks as the rectangles of
//! `paint_core::render::mark_rects`, in their order: a solid one writes its
//! colour, an inverting one writes white through a blend that multiplies
//! it by one minus the colour under it, 255 - c per channel, which is the
//! CPU's `^ 0xFFFFFF`.
//!
//! The image is a texture array of `R32_UINT` texels holding the composed
//! `0xAARRGGBB` values as they are: one slice when the image fits the
//! device's largest texture, otherwise a grid of equal slices.

use paint_core::editor::{Mark, MarkStyle};
use paint_core::render::{CHECKER_CELL, CHECKER_DARK, CHECKER_LIGHT, GRID_DARK, GRID_LIGHT, Scene, mark_rects};
use paint_core::{Rect, View};
use windows::Win32::Foundation::{E_OUTOFMEMORY, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, D3D_SRV_DIMENSION_TEXTURE2DARRAY,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_DESC,
    D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BLEND_ZERO, D3D11_BOX, D3D11_BUFFER_DESC,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE,
    D3D11_FILL_SOLID, D3D11_INPUT_ELEMENT_DESC, D3D11_INPUT_PER_INSTANCE_DATA, D3D11_MAP_WRITE_DISCARD,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_REQ_TEXTURE2D_ARRAY_AXIS_DIMENSION, D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION, D3D11_SDK_VERSION,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_ARRAY_SRV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT, D3D11CreateDevice, ID3D11BlendState, ID3D11Buffer,
    ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout, ID3D11PixelShader, ID3D11RasterizerState,
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32A32_SINT, DXGI_SAMPLE_DESC};
use windows::core::{BOOL, Error, Result, s};

// Compiled from canvas.hlsl by build.rs.
const VS_FULL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vs_full.cso"));
const PS_IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ps_image.cso"));
const VS_MARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vs_mark.cso"));
const PS_MARK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ps_mark.cso"));

/// The shaders are shader model 4, which feature level 10_0 runs.
const LEVELS: [D3D_FEATURE_LEVEL; 3] = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];

/// Pixels composed per upload call, so a whole large image is sent in
/// strips of about 4 MiB rather than one copy of it.
const STRIP_PIXELS: usize = 1 << 20;

/// The object a successful `Create*` call wrote to its out-parameter.
fn made<T>(o: Option<T>) -> Result<T> {
    o.ok_or_else(|| Error::from(E_OUTOFMEMORY))
}

/// `dirty` with each rectangle joined to the one of the same columns
/// that ends where it starts. The document reports a change one tile row
/// at a time; joined, a change over many rows is composed and sent in
/// whole strips of `STRIP_PIXELS` rather than a call per tile row.
fn merge_rows(dirty: &[Rect]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::with_capacity(dirty.len());
    // The last rectangle of each column span, by (x, width).
    let mut open = std::collections::HashMap::<(i32, i32), usize>::new();
    for r in dirty {
        match open.get(&(r.x, r.w)) {
            Some(&i) if out[i].bottom() == r.y => out[i].h += r.h,
            _ => {
                open.insert((r.x, r.w), out.len());
                out.push(*r);
            }
        }
    }
    out
}

/// A D3D11 device of a feature level the canvas shader runs on, and its
/// immediate context.
pub unsafe fn create_device(driver: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut ctx) = (None, None);
    // SAFETY: the caller's contract; the out-parameters are locals.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&LEVELS),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )?;
    }
    Ok((device.expect("D3D11CreateDevice made no device"), ctx.expect("D3D11CreateDevice made no context")))
}

/// `canvas.hlsl`'s `Frame` constant buffer, register for register.
#[repr(C)]
struct Constants {
    origin: [i32; 2],
    shown: [i32; 2],
    image: [u32; 2],
    viewport: [f32; 2],
    zoom: u32,
    cell: u32,
    workspace: u32,
    grid: u32,
    slice: [u32; 2],
    slices_x: u32,
    unused: u32,
    checker: [u32; 2],
    grid_color: [u32; 2],
}

/// One mark rectangle, as `vs_mark` reads it per instance.
#[repr(C)]
#[derive(Clone, Copy)]
struct Instance {
    rect: [i32; 4],
    color: u32,
}

/// The image texture and how the image is cut into its slices.
struct Image {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    size: (u32, u32),
    epoch: u64,
    slice: (u32, u32),
    slices_x: u32,
}

pub struct CanvasRenderer {
    device: ID3D11Device,
    vs_full: ID3D11VertexShader,
    ps_image: ID3D11PixelShader,
    vs_mark: ID3D11VertexShader,
    ps_mark: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    raster: ID3D11RasterizerState,
    invert: ID3D11BlendState,
    constants: ID3D11Buffer,
    image: Option<Image>,
    /// The largest slice side and the most slices: the device's limits,
    /// or smaller in tests.
    max_side: u32,
    max_slices: u32,
    /// The marks' rectangles for the next frame, in drawing order.
    rects: Vec<(Rect, MarkStyle)>,
    /// What `rects` was made from: the same marks in the same view give
    /// the same rectangles.
    rects_for: Option<(View, u32, Vec<Mark>)>,
    /// The instance buffer and its capacity in instances; it holds
    /// `rects` when `uploaded` is set.
    instances: Option<(ID3D11Buffer, usize)>,
    uploaded: bool,
    /// The rows of one upload strip. Kept between uploads: a buffer of a
    /// few MiB allocated afresh for each write is fresh memory from the
    /// system each time, page-faulted in again, which on a whole large
    /// image costs about as much as sending it.
    strip: Vec<u32>,
}

impl CanvasRenderer {
    /// The shaders and fixed state, created from the embedded bytecode.
    pub unsafe fn new(device: &ID3D11Device) -> Result<Self> {
        // SAFETY: the caller's contract; every descriptor is a local and
        // every out-parameter a local Option.
        unsafe {
            let (mut vs_full, mut ps_image, mut vs_mark, mut ps_mark) = (None, None, None, None);
            device.CreateVertexShader(VS_FULL, None, Some(&mut vs_full))?;
            device.CreatePixelShader(PS_IMAGE, None, Some(&mut ps_image))?;
            device.CreateVertexShader(VS_MARK, None, Some(&mut vs_mark))?;
            device.CreatePixelShader(PS_MARK, None, Some(&mut ps_mark))?;
            let per_instance = |name, format, offset| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                SemanticIndex: 0,
                Format: format,
                InputSlot: 0,
                AlignedByteOffset: offset,
                InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            };
            let elements = [
                per_instance(s!("RECT"), DXGI_FORMAT_R32G32B32A32_SINT, 0),
                per_instance(s!("COLOR"), DXGI_FORMAT_R32_UINT, 16),
            ];
            let mut layout = None;
            device.CreateInputLayout(&elements, VS_MARK, Some(&mut layout))?;
            let mut raster = None;
            let rd = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: BOOL(1),
                ..Default::default()
            };
            device.CreateRasterizerState(&rd, Some(&mut raster))?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: BOOL(1),
                // White times (1 - destination): the inverse colour.
                SrcBlend: D3D11_BLEND_INV_DEST_COLOR,
                DestBlend: D3D11_BLEND_ZERO,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_ZERO,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut invert = None;
            device.CreateBlendState(&bd, Some(&mut invert))?;
            let cd = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<Constants>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut constants = None;
            device.CreateBuffer(&cd, None, Some(&mut constants))?;
            // Feature level 10_x allows 8192 texels a side and 512 slices.
            let fl11 = device.GetFeatureLevel().0 >= D3D_FEATURE_LEVEL_11_0.0;
            let (max_side, max_slices) = if fl11 {
                (D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION, D3D11_REQ_TEXTURE2D_ARRAY_AXIS_DIMENSION)
            } else {
                (8192, 512)
            };
            Ok(Self {
                device: device.clone(),
                vs_full: made(vs_full)?,
                ps_image: made(ps_image)?,
                vs_mark: made(vs_mark)?,
                ps_mark: made(ps_mark)?,
                layout: made(layout)?,
                raster: made(raster)?,
                invert: made(invert)?,
                constants: made(constants)?,
                image: None,
                max_side,
                max_slices,
                rects: Vec::new(),
                rects_for: None,
                instances: None,
                uploaded: false,
                strip: Vec::new(),
            })
        }
    }

    /// Brings the image texture up to date with `scene`: made anew and
    /// filled when the size or the size epoch differs from the last call
    /// (a crop, a canvas resize, or the undo of one), otherwise sent the
    /// `dirty` rectangles.
    pub unsafe fn upload(
        &mut self,
        ctx: &ID3D11DeviceContext,
        scene: &impl Scene,
        epoch: u64,
        dirty: &[Rect],
    ) -> Result<()> {
        let (w, h) = scene.size();
        let bounds = Rect::new(0, 0, w as i32, h as i32);
        if self.image.as_ref().is_some_and(|i| i.size == (w, h) && i.epoch == epoch) {
            for r in merge_rows(dirty) {
                // SAFETY: the caller's contract.
                unsafe { self.write(ctx, scene, r.intersect(&bounds)) };
            }
            return Ok(());
        }
        // The old texture goes before the new one is made, so a large
        // image is never held twice.
        self.image = None;
        // SAFETY: the caller's contract.
        let image = unsafe { self.make_image(w, h, epoch)? };
        self.image = Some(image);
        // SAFETY: the caller's contract.
        unsafe { self.write(ctx, scene, bounds) };
        Ok(())
    }

    unsafe fn make_image(&self, w: u32, h: u32, epoch: u64) -> Result<Image> {
        // Equal slices, as few as fit the device's largest texture.
        let (nx, ny) = (w.div_ceil(self.max_side), h.div_ceil(self.max_side));
        if nx * ny > self.max_slices {
            return Err(E_OUTOFMEMORY.into());
        }
        let slice = (w.div_ceil(nx), h.div_ceil(ny));
        let desc = D3D11_TEXTURE2D_DESC {
            Width: slice.0,
            Height: slice.1,
            MipLevels: 1,
            ArraySize: nx * ny,
            Format: DXGI_FORMAT_R32_UINT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_UINT,
            ViewDimension: D3D_SRV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                    FirstArraySlice: 0,
                    ArraySize: nx * ny,
                },
            },
        };
        let (mut tex, mut srv) = (None, None);
        // SAFETY: the caller's contract; the descriptors are locals.
        unsafe {
            self.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
            let tex: ID3D11Texture2D = made(tex)?;
            self.device.CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut srv))?;
            Ok(Image { tex, srv: made(srv)?, size: (w, h), epoch, slice, slices_x: nx })
        }
    }

    /// Sends image rectangle `r` (inside the image) as `scene` shows it.
    unsafe fn write(&mut self, ctx: &ID3D11DeviceContext, scene: &impl Scene, r: Rect) {
        let Some(img) = &self.image else { return };
        if r.is_empty() {
            return;
        }
        let w = r.w as usize;
        let rows = (STRIP_PIXELS / w).clamp(1, r.h as usize);
        // Every pixel of the part sent is composed first, so the old
        // contents need no clearing.
        if self.strip.len() < w * rows {
            self.strip.resize(w * rows, 0);
        }
        let buf = &mut self.strip[..w * rows];
        let (tw, th) = (img.slice.0 as i32, img.slice.1 as i32);
        let mut y = r.y;
        while y < r.bottom() {
            let strip = Rect::new(r.x, y, r.w, (r.bottom() - y).min(rows as i32));
            for (i, row) in buf.chunks_exact_mut(w).take(strip.h as usize).enumerate() {
                scene.compose_row((y + i as i32) as u32, r.x as u32, row);
            }
            // Each slice the strip crosses gets its part.
            for sy in strip.y / th..=(strip.bottom() - 1) / th {
                for sx in strip.x / tw..=(strip.right() - 1) / tw {
                    let part = Rect::new(sx * tw, sy * th, tw, th).intersect(&strip);
                    let b = D3D11_BOX {
                        left: (part.x - sx * tw) as u32,
                        top: (part.y - sy * th) as u32,
                        front: 0,
                        right: (part.right() - sx * tw) as u32,
                        bottom: (part.bottom() - sy * th) as u32,
                        back: 1,
                    };
                    let first = (part.y - y) as usize * w + (part.x - r.x) as usize;
                    // SAFETY: the box lies inside slice `sy * nx + sx`, and
                    // the source rows it reads, `w` pixels apart from
                    // `first`, lie inside `buf`.
                    unsafe {
                        ctx.UpdateSubresource(
                            &img.tex,
                            (sy as u32) * img.slices_x + sx as u32,
                            Some(&b),
                            buf[first..].as_ptr().cast(),
                            (w * 4) as u32,
                            0,
                        );
                    }
                }
            }
            y = strip.bottom();
        }
    }

    /// Makes the rectangles of `marks` as `view` shows them, for the next
    /// frame. Called with the scene locked, since the marks belong to it.
    pub fn set_marks(&mut self, marks: &[Mark], view: &View, canvas_handles: u32) {
        if self.rects_for.as_ref().is_some_and(|(v, h, m)| v == view && *h == canvas_handles && m == marks) {
            return;
        }
        self.rects.clear();
        mark_rects(marks, view, canvas_handles, Rect::new(0, 0, view.viewport_w, view.viewport_h), &mut self.rects);
        self.rects_for = Some((*view, canvas_handles, marks.to_vec()));
        self.uploaded = false;
    }

    /// Draws the view into `rtv`, a target the size of the view's
    /// viewport; `workspace` is the colour around the image. Call
    /// [`upload`](Self::upload) and [`set_marks`](Self::set_marks) first.
    pub unsafe fn draw(
        &mut self,
        ctx: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        view: &View,
        workspace: u32,
    ) -> Result<()> {
        let Some(img) = &self.image else { return Ok(()) };
        let (ox, oy) = view.origin();
        let c = Constants {
            origin: [ox, oy],
            shown: [view.image_screen_w(), view.image_screen_h()],
            image: [img.size.0, img.size.1],
            viewport: [view.viewport_w as f32, view.viewport_h as f32],
            zoom: view.zoom_pct,
            cell: (CHECKER_CELL * view.ui_scale.max(1)) as u32,
            workspace,
            grid: u32::from(view.grid_shown()),
            slice: [img.slice.0, img.slice.1],
            slices_x: img.slices_x,
            unused: 0,
            checker: [CHECKER_LIGHT, CHECKER_DARK],
            grid_color: [GRID_DARK, GRID_LIGHT],
        };
        // SAFETY: the caller's contract; `c` and the arrays passed are
        // locals that outlive the calls, which copy them.
        unsafe {
            ctx.UpdateSubresource(&self.constants, 0, None, (&raw const c).cast(), 0, 0);
            // Flip-model presentation unbinds the back buffer, so the
            // target is bound every frame.
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: view.viewport_w as f32,
                Height: view.viewport_h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            ctx.RSSetState(&self.raster);
            ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, u32::MAX);
            ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs_full, None);
            ctx.PSSetShader(&self.ps_image, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(img.srv.clone())]));
            ctx.Draw(3, 0);

            if self.rects.is_empty() {
                return Ok(());
            }
            let buf = self.instance_buffer(ctx)?;
            let stride = size_of::<Instance>() as u32;
            ctx.IASetInputLayout(&self.layout);
            ctx.IASetVertexBuffers(0, 1, Some(&Some(buf)), Some(&stride), Some(&0));
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.VSSetShader(&self.vs_mark, None);
            ctx.PSSetShader(&self.ps_mark, None);
            // Runs of solid and of inverting rectangles, in order, each
            // drawn with its blend.
            let inverts = |i: usize| !matches!(self.rects[i].1, MarkStyle::Solid(_));
            let mut start = 0;
            while start < self.rects.len() {
                let inv = inverts(start);
                let end = (start..self.rects.len()).find(|&i| inverts(i) != inv).unwrap_or(self.rects.len());
                if inv {
                    ctx.OMSetBlendState(&self.invert, None, u32::MAX);
                } else {
                    ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, u32::MAX);
                }
                ctx.DrawInstanced(4, (end - start) as u32, 0, start as u32);
                start = end;
            }
        }
        Ok(())
    }

    /// The instance buffer holding `rects`, grown and refilled as needed.
    unsafe fn instance_buffer(&mut self, ctx: &ID3D11DeviceContext) -> Result<ID3D11Buffer> {
        let n = self.rects.len();
        if self.instances.as_ref().is_none_or(|(_, cap)| *cap < n) {
            let cap = n.next_power_of_two().max(64);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: (cap * size_of::<Instance>()) as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut buf = None;
            // SAFETY: the caller's contract; `desc` is a local.
            unsafe { self.device.CreateBuffer(&desc, None, Some(&mut buf))? };
            self.instances = Some((made(buf)?, cap));
            self.uploaded = false;
        }
        let (buf, _) = self.instances.as_ref().expect("made above");
        if !self.uploaded {
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: the buffer holds at least `n` instances; Map gives
            // CPU access to all of it until Unmap.
            unsafe {
                ctx.Map(buf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
                let dst = std::slice::from_raw_parts_mut(map.pData.cast::<Instance>(), n);
                for (d, (r, style)) in dst.iter_mut().zip(&self.rects) {
                    let color = match style {
                        MarkStyle::Solid(c) => *c,
                        MarkStyle::Invert | MarkStyle::Dashed => 0xFFFF_FFFF,
                    };
                    *d = Instance { rect: [r.x, r.y, r.w, r.h], color };
                }
                ctx.Unmap(buf, 0);
            }
            self.uploaded = true;
        }
        Ok(buf.clone())
    }

    /// Makes slices no larger than `side` texels, to test the slicing.
    #[cfg(test)]
    fn set_max_side(&mut self, side: u32) {
        self.max_side = side;
        self.image = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paint_core::Document;
    use paint_core::editor::HandleKind;
    use paint_core::render::{ViewColors, render_region};
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    #[test]
    fn dirty_rows_join_by_column_span() {
        let r = Rect::new;
        let dirty = [r(0, 0, 130, 64), r(0, 64, 130, 64), r(0, 128, 64, 2), r(64, 128, 66, 2), r(0, 130, 64, 5)];
        // The third row splits; its left part joins the fourth row's.
        assert_eq!(merge_rows(&dirty), vec![r(0, 0, 130, 128), r(0, 128, 64, 7), r(64, 128, 66, 2)]);
        // A gap breaks a column.
        assert_eq!(merge_rows(&[r(0, 0, 8, 4), r(0, 8, 8, 4)]), vec![r(0, 0, 8, 4), r(0, 8, 8, 4)]);
    }

    const COLORS: ViewColors = ViewColors { workspace: 0xFF80_8080, canvas_handles: 0xFFFF_FFFF };
    const ZOOMS: [u32; 21] =
        [3, 4, 7, 13, 33, 50, 58, 83, 99, 100, 101, 119, 142, 170, 245, 333, 346, 400, 450, 1700, 8000];

    struct TestScene {
        doc: Document,
        marks: Vec<Mark>,
    }

    impl Scene for TestScene {
        fn size(&self) -> (u32, u32) {
            (self.doc.width(), self.doc.height())
        }

        fn compose_row(&self, y: u32, x0: u32, out: &mut [u32]) {
            self.doc.compose_row(y, x0, out);
        }

        fn marks(&self) -> &[Mark] {
            &self.marks
        }
    }

    /// xorshift32: the same cases on every run.
    struct Rng(u32);

    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }

        fn below(&mut self, n: u32) -> u32 {
            self.next() % n.max(1)
        }
    }

    /// Random colours; alpha 255, or with `transparent` a third each of
    /// 0, 255 and anything.
    fn noise(w: u32, h: u32, transparent: bool, rng: &mut Rng) -> Document {
        let mut doc = Document::new(w, h, 0);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let a = match (transparent, rng.below(3)) {
                    (false, _) | (true, 0) => 0xFF,
                    (true, 1) => 0,
                    _ => rng.below(256),
                };
                doc.put(x, y, a << 24 | rng.next() & 0xFF_FFFF);
            }
        }
        doc
    }

    /// Marks of every kind and style over a `w` x `h` image, some
    /// overlapping and some reaching past it.
    fn marks(w: i32, h: i32) -> Vec<Mark> {
        vec![
            Mark::Outline { rect: Rect::new(1, 1, w - 2, h - 2), style: MarkStyle::Solid(0x00FF_0000) },
            Mark::Handles { rect: Rect::new(w / 4, h / 4, w / 2 + 1, h / 2 + 1), kind: HandleKind::Selection },
            Mark::Outline { rect: Rect::new(w / 4, h / 4, w / 2 + 1, h / 2 + 1), style: MarkStyle::Invert },
            Mark::Outline { rect: Rect::new(2, 3, w / 2 + 1, h / 2 + 2), style: MarkStyle::Dashed },
            Mark::Path { points: vec![(0, 0), (w - 1, h / 2), (w / 3, h - 1)], closed: true, style: MarkStyle::Invert },
            Mark::Path {
                points: vec![(w / 2, -2), (w / 2, h + 1), (0, h / 3)],
                closed: false,
                style: MarkStyle::Dashed,
            },
            Mark::Path { points: vec![(w / 3, h / 3)], closed: false, style: MarkStyle::Solid(0x0000_00FF) },
            Mark::Handles { rect: Rect::new(0, 0, w, h), kind: HandleKind::Canvas },
            Mark::DottedOutline { rect: Rect::new(-1, 2, w + 3, h - 1) },
        ]
    }

    /// A render target and a staging copy to read it back.
    struct Target {
        tex: ID3D11Texture2D,
        rtv: ID3D11RenderTargetView,
        staging: ID3D11Texture2D,
        w: usize,
        h: usize,
    }

    impl Target {
        unsafe fn new(device: &ID3D11Device, w: u32, h: u32) -> Self {
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let (mut tex, mut rtv, mut staging) = (None, None, None);
            // SAFETY: the descriptors are locals.
            unsafe {
                device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap();
                let tex = tex.unwrap();
                device.CreateRenderTargetView(&tex, None, Some(&mut rtv)).unwrap();
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap();
                Self { tex, rtv: rtv.unwrap(), staging: staging.unwrap(), w: w as usize, h: h as usize }
            }
        }

        /// The target's pixels as `0xAARRGGBB`, row after row.
        unsafe fn read(&self, ctx: &ID3D11DeviceContext) -> Vec<u32> {
            let mut out = vec![0u32; self.w * self.h];
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: the staging texture is w x h of 4-byte pixels, rows
            // `RowPitch` bytes apart, readable until Unmap.
            unsafe {
                ctx.CopyResource(&self.staging, &self.tex);
                ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
                for (y, row) in out.chunks_exact_mut(self.w).enumerate() {
                    let src = map.pData.cast::<u8>().add(y * map.RowPitch as usize).cast::<u32>();
                    row.copy_from_slice(std::slice::from_raw_parts(src, self.w));
                }
                ctx.Unmap(&self.staging, 0);
            }
            out
        }
    }

    /// Draws `scene` in `view` on the GPU and on the CPU, and records any
    /// difference.
    unsafe fn check(
        label: &str,
        r: &mut CanvasRenderer,
        (ctx, t): (&ID3D11DeviceContext, &Target),
        scene: &TestScene,
        view: &View,
        failures: &mut Vec<String>,
    ) {
        let mut want = vec![0u32; t.w * t.h];
        render_region(scene, view, Rect::new(0, 0, t.w as i32, t.h as i32), COLORS, &mut want, t.w);
        // SAFETY: the target outlives the calls.
        let got = unsafe {
            // Magenta, half transparent: a pixel the passes miss shows.
            ctx.ClearRenderTargetView(&t.rtv, &[1.0, 0.0, 1.0, 0.5]);
            r.set_marks(scene.marks(), view, COLORS.canvas_handles);
            r.draw(ctx, &t.rtv, view, COLORS.workspace).unwrap();
            t.read(ctx)
        };
        let bad: Vec<usize> = (0..want.len()).filter(|&i| want[i] != got[i]).collect();
        if !bad.is_empty() {
            let first: Vec<String> = bad
                .iter()
                .take(4)
                .map(|&i| format!("({},{}) cpu {:08X} gpu {:08X}", i % t.w, i / t.w, want[i], got[i]))
                .collect();
            failures.push(format!("{label}: {} pixels differ, first {}", bad.len(), first.join(", ")));
        }
    }

    /// Every device to test on: the hardware adapter and WARP.
    fn devices() -> Vec<(&'static str, ID3D11Device, ID3D11DeviceContext)> {
        [("hardware", D3D_DRIVER_TYPE_HARDWARE), ("WARP", D3D_DRIVER_TYPE_WARP)]
            .into_iter()
            // SAFETY: device creation takes no pointers but out-parameters.
            .filter_map(|(name, driver)| match unsafe { create_device(driver) } {
                Ok((d, c)) => Some((name, d, c)),
                Err(e) => {
                    println!("no {name} D3D11 device: {e}");
                    None
                }
            })
            .collect()
    }

    /// The shader against `render_region`, pixel for pixel: documents
    /// opaque and transparent, of odd sizes, in one texture and cut into
    /// slices; zooms across the whole range; scrolled to the start, the
    /// middle, the end and at random; grid on and off; UI scale 1 and 2;
    /// marks of every kind and style. Then the upload paths: dirty
    /// rectangles, a crop that changes the size, and a frame whose view
    /// still has the size from before the crop.
    #[test]
    fn gpu_draws_what_render_region_draws() {
        let devices = devices();
        if devices.is_empty() {
            println!("skipped: neither a hardware nor a WARP D3D11 device could be created");
            return;
        }
        for (name, device, ctx) in devices {
            let mut rng = Rng(0x2545_F491);
            let docs = [
                (noise(61, 47, false, &mut rng), true),
                (noise(53, 37, true, &mut rng), true),
                (Document::new(1, 1, 0x8012_3456), true),
                (noise(2, 3, false, &mut rng), false),
                (noise(300, 7, true, &mut rng), true),
                (noise(683, 384, true, &mut rng), true),
            ];
            let (vw, vh) = (173, 131);
            // SAFETY: the device is live for the whole test.
            let (mut r, t) = unsafe { (CanvasRenderer::new(&device).unwrap(), Target::new(&device, vw, vh)) };
            let gpu = (&ctx, &t);
            let device_side = r.max_side;
            let mut failures = Vec::new();
            let mut frames = 0;
            for (doc, with_marks) in docs {
                let (w, h) = (doc.width() as i32, doc.height() as i32);
                let mut scene = TestScene { doc, marks: if with_marks { marks(w, h) } else { Vec::new() } };
                for side in [device_side, 37] {
                    r.set_max_side(side);
                    let dirty = scene.doc.take_dirty();
                    // SAFETY: as above.
                    unsafe { r.upload(&ctx, &scene, scene.doc.size_epoch(), &dirty).unwrap() };
                    for (zi, &zoom) in ZOOMS.iter().enumerate() {
                        for s in 0..4 {
                            let i = zi * 4 + s;
                            let scale = 1 + (i % 2) as i32;
                            let mut view = View::new(w, h, 4 * scale);
                            view.ui_scale = scale;
                            view.zoom_pct = zoom;
                            view.grid = (i / 2) % 2 == 0;
                            view.set_viewport(vw as i32, vh as i32);
                            let (mx, my) = (view.max_scroll_x(), view.max_scroll_y());
                            (view.scroll_x, view.scroll_y) = match s {
                                0 => (0, 0),
                                1 => (mx / 2, my / 3),
                                2 => (mx, my),
                                _ => (rng.below(mx as u32 + 1) as i32, rng.below(my as u32 + 1) as i32),
                            };
                            let label = format!(
                                "{name}, {w}x{h}, slices of {side}, zoom {zoom}, scroll {},{}, scale {scale}, grid {}",
                                view.scroll_x, view.scroll_y, view.grid
                            );
                            // SAFETY: as above.
                            unsafe { check(&label, &mut r, gpu, &scene, &view, &mut failures) };
                            frames += 1;
                        }
                    }
                }

                // Changed pixels arrive through the dirty rectangles.
                for _ in 0..40 {
                    let (x, y) = (rng.below(w as u32) as i32, rng.below(h as u32) as i32);
                    scene.doc.put(x, y, rng.next());
                }
                let dirty = scene.doc.take_dirty();
                let mut view = View::new(w, h, 4);
                view.set_viewport(vw as i32, vh as i32);
                // SAFETY: as above.
                unsafe {
                    r.upload(&ctx, &scene, scene.doc.size_epoch(), &dirty).unwrap();
                    check(&format!("{name}, {w}x{h}, after dirty uploads"), &mut r, gpu, &scene, &view, &mut failures);
                }
                frames += 1;
                // A crop: a new size and size epoch. The first frame may
                // still have the old view.
                if w > 2 && h > 2 {
                    scene.doc.crop(Rect::new(1, 1, w - 2, h - 1));
                    let dirty = scene.doc.take_dirty();
                    // SAFETY: as above.
                    unsafe {
                        r.upload(&ctx, &scene, scene.doc.size_epoch(), &dirty).unwrap();
                        check(&format!("{name}, {w}x{h} cropped, old view"), &mut r, gpu, &scene, &view, &mut failures);
                    }
                    for zoom in [50, 100, 400] {
                        let mut view = View::new(w - 2, h - 1, 4);
                        view.zoom_pct = zoom;
                        view.grid = true;
                        view.set_viewport(vw as i32, vh as i32);
                        let label = format!("{name}, {w}x{h} cropped, zoom {zoom}");
                        // SAFETY: as above.
                        unsafe { check(&label, &mut r, gpu, &scene, &view, &mut failures) };
                    }
                    frames += 4;
                }
            }

            // An image wide enough that `2 * i * zoom` at the far end
            // passes 32 bits, in several slices.
            r.set_max_side(device_side);
            let (w, h) = (300_000, 2);
            let scene = TestScene { doc: noise(w as u32, h as u32, true, &mut rng), marks: Vec::new() };
            // SAFETY: as above.
            unsafe { r.upload(&ctx, &scene, scene.doc.size_epoch(), &[]).unwrap() };
            for zoom in [83, 100, 1700, 8000] {
                for s in 0..3 {
                    let mut view = View::new(w, h, 4);
                    view.zoom_pct = zoom;
                    view.grid = true;
                    view.set_viewport(vw as i32, vh as i32);
                    view.scroll_x = match s {
                        0 => view.max_scroll_x(),
                        1 => view.max_scroll_x() / 2,
                        _ => rng.below(view.max_scroll_x() as u32 + 1) as i32,
                    };
                    let label = format!("{name}, {w}x{h}, zoom {zoom}, scroll {}", view.scroll_x);
                    // SAFETY: as above.
                    unsafe { check(&label, &mut r, gpu, &scene, &view, &mut failures) };
                    frames += 1;
                }
            }
            println!("{name}: {frames} frames compared, {} differ", failures.len());
            assert!(
                failures.is_empty(),
                "{name}: {} of {frames} frames differ:\n{}",
                failures.len(),
                failures.join("\n")
            );
        }
    }
}
