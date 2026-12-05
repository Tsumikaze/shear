//! Frame blending: every desktop frame shown between two clip frames is
//! averaged into that clip frame, weighted by how long it was on screen, like
//! a camera shutter that stays open for the whole frame. A 240 Hz game
//! recorded at 60 fps gets smooth motion blur instead of three dropped frames
//! out of four.
//!
//! All on the GPU: each desktop image is added to a 16-bit float accumulator
//! (in linear light, so bright moving things don't darken), and at the frame
//! deadline the sum is divided by the total weight into a normal texture,
//! which the video processor converts as usual.
use windows::core::{s, Result, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const HLSL: &str = r#"
Texture2D<float4> src : register(t0);
cbuffer C : register(b0) { float weight; float srgb; float2 pad; };

float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}

float3 to_linear(float3 c) {
    return c <= 0.04045 ? c / 12.92 : pow(abs((c + 0.055) / 1.055), 2.4);
}
float3 to_srgb(float3 c) {
    return c <= 0.0031308 ? c * 12.92 : 1.055 * pow(abs(c), 1.0 / 2.4) - 0.055;
}

float4 add(float4 pos : SV_Position) : SV_Target {
    float3 c = src.Load(int3(pos.xy, 0)).rgb;
    if (srgb > 0.5) c = to_linear(saturate(c));
    return float4(c * weight, weight);
}

float4 resolve(float4 pos : SV_Position) : SV_Target {
    float4 acc = src.Load(int3(pos.xy, 0));
    float3 c = acc.a > 0 ? acc.rgb / acc.a : acc.rgb;
    if (srgb > 0.5) c = to_srgb(saturate(c));
    return float4(c, 1);
}
"#;

#[repr(C)]
struct Params {
    weight: f32,
    srgb: f32,
    pad: [f32; 2],
}

fn compile(entry: PCSTR, target: PCSTR) -> std::result::Result<Vec<u8>, String> {
    unsafe {
        let mut code = None;
        let mut errors = None;
        let r = D3DCompile(
            HLSL.as_ptr() as _,
            HLSL.len(),
            s!("blend.hlsl"),
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        );
        let text = |b: &Option<ID3DBlob>| {
            b.as_ref()
                .map(|b| String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())).to_string())
                .unwrap_or_default()
        };
        match (r, code) {
            (Ok(()), Some(c)) => Ok(std::slice::from_raw_parts(c.GetBufferPointer() as *const u8, c.GetBufferSize()).to_vec()),
            (r, _) => Err(format!("shader {}: {:?} {}", entry.to_string().unwrap_or_default(), r.err(), text(&errors))),
        }
    }
}

pub struct Blender {
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps_add: ID3D11PixelShader,
    ps_resolve: ID3D11PixelShader,
    additive: ID3D11BlendState,
    params: ID3D11Buffer,
    /// The desktop copy, read by the add pass.
    src_view: ID3D11ShaderResourceView,
    acc: ID3D11RenderTargetView,
    acc_view: ID3D11ShaderResourceView,
    /// Where the blended frame ends up (same size and format as the desktop copy).
    pub out: ID3D11Texture2D,
    out_rtv: ID3D11RenderTargetView,
    viewport: D3D11_VIEWPORT,
    srgb: bool,
    /// Weight added since the last resolve.
    total: f32,
}

impl Blender {
    /// `src`: the texture each desktop frame is copied into.
    pub fn new(device: &ID3D11Device, ctx: &ID3D11DeviceContext, src: &ID3D11Texture2D) -> std::result::Result<Self, String> {
        let vs_code = compile(s!("vs"), s!("vs_4_0"))?;
        let add_code = compile(s!("add"), s!("ps_4_0"))?;
        let resolve_code = compile(s!("resolve"), s!("ps_4_0"))?;
        Self::create(device, ctx, src, &vs_code, &add_code, &resolve_code).map_err(|e| format!("frame blending: {e}"))
    }

    fn create(device: &ID3D11Device, ctx: &ID3D11DeviceContext, src: &ID3D11Texture2D, vs_code: &[u8], add_code: &[u8], resolve_code: &[u8]) -> Result<Self> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut d);
            // 8-bit desktops are sRGB-encoded; HDR (float) desktops are linear already.
            let srgb = !matches!(d.Format, DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT);

            let mut vs = None;
            device.CreateVertexShader(vs_code, None, Some(&mut vs))?;
            let mut ps_add = None;
            device.CreatePixelShader(add_code, None, Some(&mut ps_add))?;
            let mut ps_resolve = None;
            device.CreatePixelShader(resolve_code, None, Some(&mut ps_resolve))?;

            let mut blend = D3D11_BLEND_DESC::default();
            blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_ONE,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut additive = None;
            device.CreateBlendState(&blend, Some(&mut additive))?;

            let mut params = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Params>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut params),
            )?;

            let mut src_view = None;
            device.CreateShaderResourceView(src, None, Some(&mut src_view))?;

            let mut ad = d;
            ad.Format = DXGI_FORMAT_R16G16B16A16_FLOAT;
            ad.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
            ad.MiscFlags = 0;
            let mut acc_tex = None;
            device.CreateTexture2D(&ad, None, Some(&mut acc_tex))?;
            let acc_tex = acc_tex.unwrap();
            let mut acc = None;
            device.CreateRenderTargetView(&acc_tex, None, Some(&mut acc))?;
            let mut acc_view = None;
            device.CreateShaderResourceView(&acc_tex, None, Some(&mut acc_view))?;

            let mut od = d;
            od.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
            od.MiscFlags = 0;
            let mut out = None;
            device.CreateTexture2D(&od, None, Some(&mut out))?;
            let out = out.unwrap();
            let mut out_rtv = None;
            device.CreateRenderTargetView(&out, None, Some(&mut out_rtv))?;

            let b = Self {
                ctx: ctx.clone(),
                vs: vs.unwrap(),
                ps_add: ps_add.unwrap(),
                ps_resolve: ps_resolve.unwrap(),
                additive: additive.unwrap(),
                params: params.unwrap(),
                src_view: src_view.unwrap(),
                acc: acc.unwrap(),
                acc_view: acc_view.unwrap(),
                out,
                out_rtv: out_rtv.unwrap(),
                viewport: D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: d.Width as f32, Height: d.Height as f32, MinDepth: 0.0, MaxDepth: 1.0 },
                srgb,
                total: 0.0,
            };
            b.ctx.ClearRenderTargetView(&b.acc, &[0.0; 4]);
            Ok(b)
        }
    }

    fn draw(&self, ps: &ID3D11PixelShader, input: &ID3D11ShaderResourceView, target: &ID3D11RenderTargetView, blend: Option<&ID3D11BlendState>, weight: f32) {
        unsafe {
            let p = Params { weight, srgb: if self.srgb { 1.0 } else { 0.0 }, pad: [0.0; 2] };
            self.ctx.UpdateSubresource(&self.params, 0, None, &p as *const Params as _, 0, 0);
            self.ctx.IASetInputLayout(None);
            self.ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs, None);
            self.ctx.PSSetShader(ps, None);
            self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            self.ctx.RSSetState(None);
            self.ctx.RSSetViewports(Some(&[self.viewport]));
            self.ctx.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            self.ctx.OMSetBlendState(blend, None, 0xFFFF_FFFF);
            self.ctx.PSSetShaderResources(0, Some(&[Some(input.clone())]));
            self.ctx.Draw(3, 0);
            // Unbind so the textures can be written / read elsewhere.
            self.ctx.PSSetShaderResources(0, Some(&[None]));
            self.ctx.OMSetRenderTargets(None, None);
        }
    }

    /// Add the current desktop copy, shown for `weight` of a clip frame.
    pub fn add(&mut self, weight: f32) {
        if weight <= 0.0 {
            return;
        }
        self.draw(&self.ps_add, &self.src_view, &self.acc, Some(&self.additive), weight);
        self.total += weight;
    }

    /// Write the blended frame into `out` and start a new one.
    pub fn resolve(&mut self) {
        self.draw(&self.ps_resolve, &self.acc_view, &self.out_rtv, None, 1.0);
        unsafe { self.ctx.ClearRenderTargetView(&self.acc, &[0.0; 4]) };
        self.total = 0.0;
    }

    /// Nothing was added yet in this frame (e.g. right after a rebuild).
    pub fn is_empty(&self) -> bool {
        self.total <= 0.0
    }
}
