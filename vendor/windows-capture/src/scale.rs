//! GPU scaling of captured frames into the encoder's frame size (AutoRecord patch).
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_RATIONAL;
use windows::core::Interface;

/// Largest centred rectangle with the source's aspect ratio inside the target.
pub fn fit(source: (u32, u32), target: (u32, u32)) -> RECT {
    let (sw, sh, tw, th) = (source.0 as u64, source.1 as u64, target.0 as u64, target.1 as u64);
    let (width, height) =
        if sw * th > sh * tw { (tw, sh * tw / sw) } else { (sw * th / sh, th) };
    let (left, top) = (((tw - width) / 2) as i32, ((th - height) / 2) as i32);
    RECT { left, top, right: left + width as i32, bottom: top + height as i32 }
}

/// A video processor for one source and target size.
pub struct Scaler {
    source: (u32, u32),
    target: (u32, u32),
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Scaler {
    /// Sets up scaling from `source` to `target` (width, height).
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        source: (u32, u32),
        target: (u32, u32),
    ) -> windows::core::Result<Self> {
        let video_device: ID3D11VideoDevice = device.cast()?;
        let video_context: ID3D11VideoContext = context.cast()?;
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: source.0,
            InputHeight: source.1,
            OutputFrameRate: rate,
            OutputWidth: target.0,
            OutputHeight: target.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        unsafe {
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let whole = RECT { left: 0, top: 0, right: source.0 as i32, bottom: source.1 as i32 };
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&whole));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&fit(source, target)));
            // Zeroed RGBA is opaque enough for BGRA video: black bars around a different aspect ratio.
            let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
            video_context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black);
            Ok(Self { source, target, device: video_device, context: video_context, enumerator, processor })
        }
    }

    /// Whether this scaler was built for these sizes.
    pub fn matches(&self, source: (u32, u32), target: (u32, u32)) -> bool {
        self.source == source && self.target == target
    }

    /// Draws the whole `source` texture into `target`, keeping its aspect ratio.
    pub fn blit(&self, source: &ID3D11Texture2D, target: &ID3D11Texture2D) -> windows::core::Result<()> {
        let input_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 },
            },
        };
        let output_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        unsafe {
            let mut input = None;
            self.device.CreateVideoProcessorInputView(source, &self.enumerator, &input_desc, Some(&mut input))?;
            let mut output = None;
            self.device.CreateVideoProcessorOutputView(target, &self.enumerator, &output_desc, Some(&mut output))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(
                &self.processor,
                output.as_ref().expect("output view"),
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result
        }
    }
}
