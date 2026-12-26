use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::encoder;
use crate::power::HighResTimerGuard;
use crate::settings::QualityProfile;

#[derive(Debug, Clone)]
pub struct NativeCaptureConfig {
    pub output_idx: u32,
    pub fps: u32,
    pub segment_duration_secs: u32,
    pub quality_profile: QualityProfile,
    pub draw_mouse: bool,
}

pub struct NativeVideoBridge {
    url: String,
    width: u32,
    height: u32,
    fps: u32,
    encoder_name: String,
    handle: Option<JoinHandle<()>>,
    stop_flag: Arc<AtomicBool>,
    error_slot: Arc<Mutex<Option<String>>>,
}

impl NativeVideoBridge {
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn encoder_name(&self) -> &str {
        &self.encoder_name
    }

    pub fn take_error(&self) -> Option<String> {
        self.error_slot.lock().ok().and_then(|mut g| g.take())
    }

    pub fn is_alive(&self) -> bool {
        self.handle.as_ref().is_some_and(|h| !h.is_finished())
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for NativeVideoBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Computes MPEG-2 CRC32 (polynomial `0x04C11DB7`) for PAT/PMT PSI tables.
fn mpeg2_crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Minimal single-video-stream MPEG-TS muxer so FFmpeg receives exact 90 kHz PTS/PCR timestamps
/// on every Annex-B H.264 frame (eliminating raw `-f h264` interleaver stalls and warnings).
struct MpegTsVideoMuxer {
    pat_cc: u8,
    pmt_cc: u8,
    vid_cc: u8,
    buf: Vec<u8>,
}

impl MpegTsVideoMuxer {
    fn new() -> Self {
        Self {
            pat_cc: 0,
            pmt_cc: 0,
            vid_cc: 0,
            buf: Vec::with_capacity(64 * 1024),
        }
    }

    fn write_psi(&mut self, pid: u16, cc: &mut u8, section: &[u8]) {
        let mut pkt = [0xFFu8; 188];
        pkt[0] = 0x47;
        pkt[1] = 0x40 | ((pid >> 8) as u8 & 0x1F);
        pkt[2] = (pid & 0xFF) as u8;
        pkt[3] = 0x10 | (*cc & 0x0F);
        *cc = (*cc + 1) & 0x0F;
        pkt[4] = 0x00; // pointer_field
        let end = 5 + section.len();
        pkt[5..end].copy_from_slice(section);
        let crc = mpeg2_crc32(section);
        pkt[end..end + 4].copy_from_slice(&crc.to_be_bytes());
        self.buf.extend_from_slice(&pkt);
    }

    fn write_pat_pmt(&mut self) {
        const PAT: [u8; 12] = [
            0x00, 0xB0, 0x0D, 0x00, 0x01, 0xC1, 0x00, 0x00, 0x00, 0x01, 0xF0, 0x00,
        ];
        const PMT: [u8; 17] = [
            0x02, 0xB0, 0x12, 0x00, 0x01, 0xC1, 0x00, 0x00, 0xE1, 0x00, 0xF0, 0x00, 0x1B, 0xE1,
            0x00, 0xF0, 0x00,
        ];
        let mut pat_cc = self.pat_cc;
        self.write_psi(0x0000, &mut pat_cc, &PAT);
        self.pat_cc = pat_cc;
        let mut pmt_cc = self.pmt_cc;
        self.write_psi(0x1000, &mut pmt_cc, &PMT);
        self.pmt_cc = pmt_cc;
    }

    fn is_annex_b_idr(data: &[u8]) -> bool {
        let n = data.len();
        let mut i = 0usize;
        while i + 4 < n {
            let start_code_len = if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
                3
            } else if i + 5 < n
                && data[i] == 0
                && data[i + 1] == 0
                && data[i + 2] == 0
                && data[i + 3] == 1
            {
                4
            } else {
                i += 1;
                continue;
            };
            let nal_type = data[i + start_code_len] & 0x1F;
            if nal_type == 5 || nal_type == 7 {
                return true;
            }
            i += start_code_len + 1;
        }
        false
    }

    fn encode_pts(pts: u64) -> [u8; 5] {
        let p = pts & ((1u64 << 33) - 1);
        [
            0x21 | (((p >> 30) & 0x07) << 1) as u8,
            ((p >> 22) & 0xFF) as u8,
            0x01 | (((p >> 15) & 0x7F) << 1) as u8,
            ((p >> 7) & 0xFF) as u8,
            0x01 | ((p & 0x7F) << 1) as u8,
        ]
    }

    fn write_frame(
        &mut self,
        writer: &mut impl Write,
        annex_b: &[u8],
        pts_90k: u64,
        is_keyframe: bool,
    ) -> Result<(), String> {
        if annex_b.is_empty() {
            return Ok(());
        }
        self.buf.clear();
        if is_keyframe {
            self.write_pat_pmt();
        }

        let has_aud = (annex_b.len() >= 5
            && annex_b[0] == 0
            && annex_b[1] == 0
            && annex_b[2] == 0
            && annex_b[3] == 1
            && (annex_b[4] & 0x1F) == 9)
            || (annex_b.len() >= 4
                && annex_b[0] == 0
                && annex_b[1] == 0
                && annex_b[2] == 1
                && (annex_b[3] & 0x1F) == 9);
        let pts_bytes = Self::encode_pts(pts_90k);
        let pes_hdr: [u8; 14] = [
            0x00, 0x00, 0x01, 0xE0, 0x00, 0x00, 0x80, 0x80, 0x05, pts_bytes[0], pts_bytes[1],
            pts_bytes[2], pts_bytes[3], pts_bytes[4],
        ];
        const AUD: [u8; 6] = [0x00, 0x00, 0x00, 0x01, 0x09, 0xF0];

        let extra_len = pes_hdr.len() + if has_aud { 0 } else { AUD.len() };
        let total_len = extra_len + annex_b.len();
        let mut cursor = 0usize;
        let mut first = true;

        let copy_slice = |dst: &mut [u8], pos: usize, len: usize| {
            let mut written = 0usize;
            while written < len {
                let gpos = pos + written;
                let dst_slice = &mut dst[written..len];
                if gpos < pes_hdr.len() {
                    let take = (pes_hdr.len() - gpos).min(dst_slice.len());
                    dst_slice[..take].copy_from_slice(&pes_hdr[gpos..gpos + take]);
                    written += take;
                } else if !has_aud && gpos < extra_len {
                    let apos = gpos - pes_hdr.len();
                    let take = (AUD.len() - apos).min(dst_slice.len());
                    dst_slice[..take].copy_from_slice(&AUD[apos..apos + take]);
                    written += take;
                } else {
                    let dpos = gpos - extra_len;
                    let take = (annex_b.len() - dpos).min(dst_slice.len());
                    dst_slice[..take].copy_from_slice(&annex_b[dpos..dpos + take]);
                    written += take;
                }
            }
        };

        while cursor < total_len {
            let rem = total_len - cursor;
            let mut pkt = [0xFFu8; 188];
            pkt[0] = 0x47;
            pkt[1] = if first { 0x41 } else { 0x01 };
            pkt[2] = 0x00; // PID 0x0100

            if first && is_keyframe {
                let pcr_base = pts_90k & ((1u64 << 33) - 1);
                let max_payload = 176usize;
                let payload_len = rem.min(max_payload);
                let af_len = 183 - payload_len;
                pkt[3] = 0x30 | (self.vid_cc & 0x0F);
                pkt[4] = af_len as u8;
                pkt[5] = 0x50; // random_access_indicator | PCR_flag
                pkt[6] = (pcr_base >> 25) as u8;
                pkt[7] = (pcr_base >> 17) as u8;
                pkt[8] = (pcr_base >> 9) as u8;
                pkt[9] = (pcr_base >> 1) as u8;
                pkt[10] = (((pcr_base & 1) << 7) as u8) | 0x7E;
                pkt[11] = 0x00;
                // bytes 12..188-payload_len are already 0xFF stuffing
                let start = 188 - payload_len;
                copy_slice(&mut pkt[start..188], cursor, payload_len);
                cursor += payload_len;
            } else if rem < 184 {
                let stuff = 184 - rem;
                pkt[3] = 0x30 | (self.vid_cc & 0x0F);
                pkt[4] = (stuff - 1) as u8;
                if stuff >= 2 {
                    pkt[5] = 0x00;
                }
                let start = 188 - rem;
                copy_slice(&mut pkt[start..188], cursor, rem);
                cursor += rem;
            } else {
                pkt[3] = 0x10 | (self.vid_cc & 0x0F);
                copy_slice(&mut pkt[4..188], cursor, 184);
                cursor += 184;
            }

            self.vid_cc = (self.vid_cc + 1) & 0x0F;
            self.buf.extend_from_slice(&pkt);
            first = false;
        }

        writer
            .write_all(&self.buf)
            .map_err(|e| format!("Video TCP write failed: {e}"))
    }
}

/// Computes target average and peak bitrates (bps) for the Media Foundation Hardware H.264 MFT,
/// matching `encoder.rs` resolution + FPS + quality profile scaling.
pub fn compute_mf_bitrates_bps(
    resolution: (u32, u32),
    fps: u32,
    profile: QualityProfile,
) -> (u32, u32, u32) {
    let base_max_kbps: u32 = match profile {
        QualityProfile::Balanced => 9_000,
        QualityProfile::High => 15_000,
        QualityProfile::Ultra => 24_000,
    };
    let scale = encoder::resolution_bitrate_scale(Some(resolution)) * encoder::fps_bitrate_scale(fps);
    let max_kbps = encoder::scale_bitrate_kbps(base_max_kbps, scale);
    let avg_kbps = encoder::scale_bitrate_kbps(((base_max_kbps as f64) * 0.65) as u32, scale);
    let buf_bytes = (max_kbps.saturating_mul(1000) / 8).saturating_mul(2).max(256_000);
    (avg_kbps.saturating_mul(1000), max_kbps.saturating_mul(1000), buf_bytes)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::{Interface, GUID};
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::Variant::VARIANT;
    use windows::Foundation::TypedEventHandler;
    use windows::Graphics::Capture::{
        Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
    };
    use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
    use windows::Graphics::DirectX::DirectXPixelFormat;
    use windows::Graphics::SizeInt32;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
        ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice,
        ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
        ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
        D3D11_BIND_VIDEO_ENCODER, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
        D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_STREAM,
        D3D11_VIDEO_USAGE_OPTIMAL_QUALITY, D3D11_VPIV_DIMENSION_TEXTURE2D,
        D3D11_VPOV_DIMENSION_TEXTURE2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
        IDXGIResource,
    };
    use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS, HMONITOR};
    use windows::Win32::Media::MediaFoundation::{
        eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncH264VLevel5_2,
        eAVEncH264VProfile_High, ICodecAPI, IMFActivate, IMFDXGIDeviceManager,
        IMFMediaEventGenerator, IMFMediaType, IMFTransform, MFCreateDXGIDeviceManager,
        MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateSample, MFMediaType_Video,
        MFStartup, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
        MFVideoInterlace_Progressive, MFNominalRange_16_235, MFVideoPrimaries_BT709,
        MFVideoTransFunc_709, MFVideoTransferMatrix_BT709,
        CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonLowLatency,
        CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate,
        CODECAPI_AVEncCommonQualityVsSpeed, CODECAPI_AVEncCommonRateControlMode,
        CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
        CODECAPI_AVEncVideoForceKeyFrame, METransformHaveOutput, METransformNeedInput,
        MFSTARTUP_NOSOCKET, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE,
        MFT_ENUM_FLAG_SORTANDFILTER, MFT_FRIENDLY_NAME_Attribute,
        MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
        MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MF_MT_AVG_BITRATE,
        MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
        MF_MT_MPEG2_LEVEL, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
        MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
        MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION,
    };
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::WinRT::Direct3D11::{
        CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
    };
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

    static MF_INIT: OnceLock<Result<(), String>> = OnceLock::new();

    fn ensure_mf_startup() -> Result<(), String> {
        MF_INIT
            .get_or_init(|| unsafe {
                let _ = RoInitialize(RO_INIT_MULTITHREADED);
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
                    .map_err(|e| format!("MFStartup failed: {e}"))
            })
            .clone()
    }

    struct ComThreadGuard {
        ro_ok: bool,
        co_ok: bool,
    }

    impl ComThreadGuard {
        fn init() -> Self {
            unsafe {
                let ro_ok = RoInitialize(RO_INIT_MULTITHREADED).is_ok();
                let co_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                Self { ro_ok, co_ok }
            }
        }
    }

    impl Drop for ComThreadGuard {
        fn drop(&mut self) {
            unsafe {
                if self.co_ok {
                    CoUninitialize();
                }
                if self.ro_ok {
                    RoUninitialize();
                }
            }
        }
    }

    fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
        ((hi as u64) << 32) | (lo as u64)
    }

    fn find_adapter_and_monitor(
        output_idx: u32,
    ) -> Result<(IDXGIAdapter1, HMONITOR, u32, u32, u32), String> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()
                .map_err(|e| format!("CreateDXGIFactory1 failed: {e}"))?;
            let mut global_idx: u32 = 0;
            let mut adapter_idx: u32 = 0;
            while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                let vendor_id = adapter.GetDesc1().map(|d| d.VendorId).unwrap_or(0);
                let mut local_idx: u32 = 0;
                while let Ok(output) = adapter.EnumOutputs(local_idx) {
                    if global_idx == output_idx {
                        let desc = output
                            .GetDesc()
                            .map_err(|e| format!("IDXGIOutput::GetDesc failed: {e}"))?;
                        // Always query physical pixel dimensions via EnumDisplaySettingsW so
                        // DPI scaling (e.g. 125% turning 2560x1440 into 2048x1152) never downscales capture.
                        let mut dm = DEVMODEW {
                            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                            ..Default::default()
                        };
                        let (w, h) = if EnumDisplaySettingsW(
                            windows::core::PCWSTR(desc.DeviceName.as_ptr()),
                            ENUM_CURRENT_SETTINGS,
                            &mut dm,
                        )
                        .as_bool()
                            && dm.dmPelsWidth >= 2
                            && dm.dmPelsHeight >= 2
                        {
                            (dm.dmPelsWidth & !1, dm.dmPelsHeight & !1)
                        } else {
                            let rw = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left)
                                .max(2) as u32
                                & !1;
                            let rh = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top)
                                .max(2) as u32
                                & !1;
                            (rw, rh)
                        };
                        return Ok((adapter, desc.Monitor, w, h, vendor_id));
                    }
                    global_idx += 1;
                    local_idx += 1;
                }
                adapter_idx += 1;
            }
            Err(format!("DXGI output_idx={output_idx} not found."))
        }
    }

    fn create_d3d11_device_for_adapter(
        adapter: &IDXGIAdapter1,
    ) -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let adapter_base: IDXGIAdapter = adapter
                .cast()
                .map_err(|e| format!("Cast IDXGIAdapter failed: {e}"))?;
            D3D11CreateDevice(
                &adapter_base,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;

            let device = device.ok_or_else(|| "D3D11CreateDevice returned null device".to_string())?;
            let context =
                context.ok_or_else(|| "D3D11CreateDevice returned null context".to_string())?;

            if let Ok(mt) = context.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            Ok((device, context))
        }
    }

    fn create_capture_item_for_monitor(hmon: HMONITOR) -> Result<GraphicsCaptureItem, String> {
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
                .map_err(|e| format!("IGraphicsCaptureItemInterop unavailable: {e}"))?;
            interop
                .CreateForMonitor::<GraphicsCaptureItem>(hmon)
                .map_err(|e| format!("CreateForMonitor failed: {e}"))
        }
    }

    fn create_bgra_texture(device: &ID3D11Device, width: u32, height: u32) -> Result<ID3D11Texture2D, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        unsafe {
            let mut tex: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .map_err(|e| format!("CreateTexture2D(BGRA) failed: {e}"))?;
            tex.ok_or_else(|| "CreateTexture2D(BGRA) returned null".to_string())
        }
    }

    fn create_nv12_texture(device: &ID3D11Device, width: u32, height: u32) -> Result<ID3D11Texture2D, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        unsafe {
            let mut tex: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .map_err(|e| format!("CreateTexture2D(NV12) failed: {e}"))?;
            tex.ok_or_else(|| "CreateTexture2D(NV12) returned null".to_string())
        }
    }

    struct VideoColorConverter {
        video_context: ID3D11VideoContext,
        processor: ID3D11VideoProcessor,
        input_view: ID3D11VideoProcessorInputView,
        output_views: Vec<ID3D11VideoProcessorOutputView>,
    }

    impl VideoColorConverter {
        fn new(
            device: &ID3D11Device,
            context: &ID3D11DeviceContext,
            width: u32,
            height: u32,
            fps: u32,
            src_bgra: &ID3D11Texture2D,
            dst_nv12_ring: &[ID3D11Texture2D],
        ) -> Result<Self, String> {
            unsafe {
                let video_device: ID3D11VideoDevice = device
                    .cast()
                    .map_err(|e| format!("ID3D11VideoDevice unavailable: {e}"))?;
                let video_context: ID3D11VideoContext = context
                    .cast()
                    .map_err(|e| format!("ID3D11VideoContext unavailable: {e}"))?;

                let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
                    InputWidth: width,
                    InputHeight: height,
                    OutputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
                    OutputWidth: width,
                    OutputHeight: height,
                    Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
                };
                let enumerator: ID3D11VideoProcessorEnumerator = video_device
                    .CreateVideoProcessorEnumerator(&content_desc)
                    .map_err(|e| format!("CreateVideoProcessorEnumerator failed: {e}"))?;
                let processor: ID3D11VideoProcessor = video_device
                    .CreateVideoProcessor(&enumerator, 0)
                    .map_err(|e| format!("CreateVideoProcessor failed: {e}"))?;

                let rect = RECT {
                    left: 0,
                    top: 0,
                    right: width as i32,
                    bottom: height as i32,
                };
                video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&rect));
                video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&rect));
                video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&rect));

                // Full RGB sRGB/709 -> TV-range BT.709 YCbCr conversion directly on GPU.
                if let Ok(vc1) = video_context.cast::<ID3D11VideoContext1>() {
                    vc1.VideoProcessorSetStreamColorSpace1(
                        &processor,
                        0,
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    );
                    vc1.VideoProcessorSetOutputColorSpace1(
                        &processor,
                        DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    );
                }

                let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: 0,
                        },
                    },
                };
                let mut input_view: Option<ID3D11VideoProcessorInputView> = None;
                let src_res: ID3D11Texture2D = src_bgra.clone();
                video_device
                    .CreateVideoProcessorInputView(&src_res, &enumerator, &in_desc, Some(&mut input_view))
                    .map_err(|e| format!("CreateVideoProcessorInputView failed: {e}"))?;
                let input_view =
                    input_view.ok_or_else(|| "VideoProcessorInputView null".to_string())?;

                let mut output_views = Vec::with_capacity(dst_nv12_ring.len());
                for tex in dst_nv12_ring {
                    let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                        Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                            Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPOV {
                                MipSlice: 0,
                            },
                        },
                    };
                    let mut ov: Option<ID3D11VideoProcessorOutputView> = None;
                    video_device
                        .CreateVideoProcessorOutputView(tex, &enumerator, &out_desc, Some(&mut ov))
                        .map_err(|e| format!("CreateVideoProcessorOutputView failed: {e}"))?;
                    output_views.push(ov.ok_or_else(|| "VideoProcessorOutputView null".to_string())?);
                }

                Ok(Self {
                    video_context,
                    processor,
                    input_view,
                    output_views,
                })
            }
        }

        fn convert_to_slot(&self, slot: usize) -> Result<(), String> {
            unsafe {
                let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                    Enable: true.into(),
                    pInputSurface: core::mem::ManuallyDrop::new(Some(self.input_view.clone())),
                    ..Default::default()
                };
                let streams = [stream];
                let res = self.video_context.VideoProcessorBlt(
                    &self.processor,
                    &self.output_views[slot],
                    0,
                    &streams,
                );
                // Drop cloned input-view COM ref manually after VideoProcessorBlt completes.
                let _ = core::mem::ManuallyDrop::into_inner(
                    std::ptr::read(&streams[0].pInputSurface),
                );
                res.map_err(|e| format!("VideoProcessorBlt failed: {e}"))
            }
        }
    }

    fn set_codec_u32(codec: &ICodecAPI, guid: &GUID, value: u32) {
        unsafe {
            let var = VARIANT::from(value);
            let _ = codec.SetValue(guid, &var);
        }
    }

    fn set_codec_bool(codec: &ICodecAPI, guid: &GUID, value: bool) {
        unsafe {
            let var = VARIANT::from(value);
            let _ = codec.SetValue(guid, &var);
        }
    }

    struct HardwareH264Encoder {
        mft: IMFTransform,
        event_gen: Option<IMFMediaEventGenerator>,
        codec_api: Option<ICodecAPI>,
        provides_samples: bool,
        _dxgi_manager: IMFDXGIDeviceManager,
        friendly_name: String,
    }

    impl HardwareH264Encoder {
        fn new(
            d3d_device: &ID3D11Device,
            vendor_id: u32,
            width: u32,
            height: u32,
            fps: u32,
            segment_duration_secs: u32,
            profile: QualityProfile,
        ) -> Result<Self, String> {
            unsafe {
                let mut reset_token: u32 = 0;
                let mut dxgi_manager: Option<IMFDXGIDeviceManager> = None;
                MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_manager)
                    .map_err(|e| format!("MFCreateDXGIDeviceManager failed: {e}"))?;
                let dxgi_manager =
                    dxgi_manager.ok_or_else(|| "IMFDXGIDeviceManager null".to_string())?;
                dxgi_manager
                    .ResetDevice(d3d_device, reset_token)
                    .map_err(|e| format!("IMFDXGIDeviceManager::ResetDevice failed: {e}"))?;

                let out_info = MFT_REGISTER_TYPE_INFO {
                    guidMajorType: MFMediaType_Video,
                    guidSubtype: MFVideoFormat_H264,
                };
                let mut activate_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
                let mut count: u32 = 0;
                MFTEnumEx(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                    None,
                    Some(&out_info),
                    &mut activate_ptr,
                    &mut count,
                )
                .map_err(|e| format!("MFTEnumEx failed: {e}"))?;

                if count == 0 || activate_ptr.is_null() {
                    if !activate_ptr.is_null() {
                        CoTaskMemFree(Some(activate_ptr.cast()));
                    }
                    return Err("No hardware H.264 Media Foundation encoder found.".to_string());
                }

                let slice = std::slice::from_raw_parts_mut(activate_ptr, count as usize);
                let preferred_vendor = match vendor_id {
                    0x10DE => Some("nvidia"),
                    0x1002 => Some("amd"),
                    0x8086 => Some("intel"),
                    _ => None,
                };
                let mut candidates: Vec<(IMFActivate, String)> = Vec::new();
                for (i, slot) in slice.iter_mut().enumerate() {
                    let Some(activate) = slot.take() else {
                        continue;
                    };
                    let mut name_buf = [0u16; 128];
                    let mut name_len: u32 = 0;
                    let friendly_name = if activate
                        .GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name_buf, Some(&mut name_len))
                        .is_ok()
                    {
                        String::from_utf16_lossy(&name_buf[..name_len as usize])
                    } else {
                        format!("HW H.264 MFT #{i}")
                    };
                    candidates.push((activate, friendly_name));
                }
                CoTaskMemFree(Some(activate_ptr.cast()));

                // Sort vendor-matching MFTs first (critical on dual-GPU Ryzen iGPU + RTX systems).
                if let Some(tag) = preferred_vendor {
                    candidates.sort_by_key(|(_, name)| !name.to_ascii_lowercase().contains(tag));
                }

                let mut chosen: Option<(IMFTransform, String, bool)> = None;
                let mut last_err = String::from("No D3D11-aware hardware H.264 MFT found.");
                for (activate, friendly_name) in candidates {
                    let mft: IMFTransform = match activate.ActivateObject() {
                        Ok(m) => m,
                        Err(e) => {
                            last_err = format!("{friendly_name}: ActivateObject failed: {e}");
                            continue;
                        }
                    };

                    let mut is_async = false;
                    let mut d3d11_aware = 0u32;
                    if let Ok(attrs) = mft.GetAttributes() {
                        if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                            is_async = true;
                            let _ = attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
                        }
                        d3d11_aware = attrs
                            .GetUINT32(&windows::Win32::Media::MediaFoundation::MF_SA_D3D11_AWARE)
                            .unwrap_or(0);
                    }

                    if d3d11_aware == 0 {
                        last_err = format!("{friendly_name}: not D3D11-aware");
                        continue;
                    }

                    match mft.ProcessMessage(
                        MFT_MESSAGE_SET_D3D_MANAGER,
                        dxgi_manager.as_raw() as usize,
                    ) {
                        Ok(()) => {
                            chosen = Some((mft, friendly_name, is_async));
                            break;
                        }
                        Err(e) => {
                            last_err = format!(
                                "{friendly_name} (async={is_async}): SET_D3D_MANAGER failed: {e}"
                            );
                        }
                    }
                }

                let (mft, friendly_name, is_async) = chosen.ok_or(last_err)?;

                let (avg_bps, max_bps, buf_bytes) =
                    compute_mf_bitrates_bps((width, height), fps, profile);

                let codec_api = mft.cast::<ICodecAPI>().ok();
                if let Some(ref codec) = codec_api {
                    set_codec_u32(
                        codec,
                        &CODECAPI_AVEncCommonRateControlMode,
                        eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
                    );
                    set_codec_u32(codec, &CODECAPI_AVEncCommonMeanBitRate, avg_bps);
                    set_codec_u32(codec, &CODECAPI_AVEncCommonMaxBitRate, max_bps);
                    set_codec_u32(codec, &CODECAPI_AVEncCommonBufferSize, buf_bytes);
                    set_codec_u32(codec, &CODECAPI_AVEncCommonQualityVsSpeed, 33);
                    set_codec_u32(
                        codec,
                        &CODECAPI_AVEncMPVGOPSize,
                        fps.max(1) * segment_duration_secs.max(1),
                    );
                    set_codec_u32(codec, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
                    set_codec_bool(codec, &CODECAPI_AVEncCommonLowLatency, true);
                }

                let out_type: IMFMediaType = MFCreateMediaType()
                    .map_err(|e| format!("MFCreateMediaType(out) failed: {e}"))?;
                out_type
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT32(&MF_MT_AVG_BITRATE, avg_bps)
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                    .map_err(|e| e.to_string())?;
                out_type
                    .SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                    .map_err(|e| e.to_string())?;
                let _ = out_type.SetUINT32(&MF_MT_MPEG2_LEVEL, eAVEncH264VLevel5_2.0 as u32);
                mft.SetOutputType(0, &out_type, 0)
                    .map_err(|e| format!("MFT::SetOutputType failed: {e}"))?;

                let in_type: IMFMediaType = MFCreateMediaType()
                    .map_err(|e| format!("MFCreateMediaType(in) failed: {e}"))?;
                in_type
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                    .map_err(|e| e.to_string())?;
                in_type
                    .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                    .map_err(|e| e.to_string())?;
                in_type
                    .SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))
                    .map_err(|e| e.to_string())?;
                in_type
                    .SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))
                    .map_err(|e| e.to_string())?;
                in_type
                    .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                    .map_err(|e| e.to_string())?;
                let _ = in_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
                let _ = in_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                let _ = in_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                let _ = in_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
                mft.SetInputType(0, &in_type, 0)
                    .map_err(|e| format!("MFT::SetInputType failed: {e}"))?;

                let out_stream_info = mft
                    .GetOutputStreamInfo(0)
                    .map_err(|e| format!("GetOutputStreamInfo failed: {e}"))?;
                let provides_samples =
                    (out_stream_info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0;

                mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                    .map_err(|e| format!("MFT_MESSAGE_NOTIFY_BEGIN_STREAMING failed: {e}"))?;
                mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                    .map_err(|e| format!("MFT_MESSAGE_NOTIFY_START_OF_STREAM failed: {e}"))?;

                let event_gen = if is_async {
                    mft.cast::<IMFMediaEventGenerator>().ok()
                } else {
                    None
                };

                Ok(Self {
                    mft,
                    event_gen,
                    codec_api,
                    provides_samples,
                    _dxgi_manager: dxgi_manager,
                    friendly_name,
                })
            }
        }

        fn force_keyframe(&self) {
            if let Some(ref codec) = self.codec_api {
                set_codec_u32(codec, &CODECAPI_AVEncVideoForceKeyFrame, 1);
            }
        }

        fn submit_texture(
            &self,
            tex: &ID3D11Texture2D,
            sample_time_100ns: i64,
            duration_100ns: i64,
        ) -> Result<(), String> {
            unsafe {
                let dxgi_res: IDXGIResource = tex.cast().map_err(|e| e.to_string())?;
                let buffer = MFCreateDXGISurfaceBuffer(
                    &ID3D11Texture2D::IID,
                    &dxgi_res,
                    0,
                    false,
                )
                .map_err(|e| format!("MFCreateDXGISurfaceBuffer failed: {e}"))?;
                let sample = MFCreateSample().map_err(|e| format!("MFCreateSample failed: {e}"))?;
                sample.AddBuffer(&buffer).map_err(|e| e.to_string())?;
                sample.SetSampleTime(sample_time_100ns).map_err(|e| e.to_string())?;
                sample.SetSampleDuration(duration_100ns).map_err(|e| e.to_string())?;
                self.mft
                    .ProcessInput(0, &sample, 0)
                    .map_err(|e| format!("MFT::ProcessInput failed: {e}"))
            }
        }

        fn drain_output(
            &self,
            muxer: &mut MpegTsVideoMuxer,
            writer: &mut impl Write,
            pts_90k: u64,
        ) -> Result<usize, String> {
            unsafe {
                let mut total_written = 0usize;
                let mut out_buf = MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: core::mem::ManuallyDrop::new(None),
                    dwStatus: 0,
                    pEvents: core::mem::ManuallyDrop::new(None),
                };
                if !self.provides_samples {
                    let s = MFCreateSample().map_err(|e| e.to_string())?;
                    out_buf.pSample = core::mem::ManuallyDrop::new(Some(s));
                }
                let mut status: u32 = 0;
                let res = self.mft.ProcessOutput(0, std::slice::from_mut(&mut out_buf), &mut status);
                let sample_opt = core::mem::ManuallyDrop::take(&mut out_buf.pSample);
                let _events_opt = core::mem::ManuallyDrop::take(&mut out_buf.pEvents);
                if res.is_ok() {
                    if let Some(sample) = sample_opt {
                        let media_buf = sample
                            .ConvertToContiguousBuffer()
                            .map_err(|e| format!("ConvertToContiguousBuffer failed: {e}"))?;
                        let mut ptr_data: *mut u8 = std::ptr::null_mut();
                        let mut cur_len: u32 = 0;
                        media_buf
                            .Lock(&mut ptr_data, None, Some(&mut cur_len))
                            .map_err(|e| format!("MediaBuffer::Lock failed: {e}"))?;
                        let bytes = std::slice::from_raw_parts(ptr_data, cur_len as usize);
                        let is_key = MpegTsVideoMuxer::is_annex_b_idr(bytes);
                        let write_res = muxer.write_frame(writer, bytes, pts_90k, is_key);
                        let _ = media_buf.Unlock();
                        write_res?;
                        total_written += cur_len as usize;
                    }
                }
                Ok(total_written)
            }
        }
    }

    pub fn start_native_capture_bridge(
        config: NativeCaptureConfig,
        stop_flag: Arc<AtomicBool>,
    ) -> Result<NativeVideoBridge, String> {
        ensure_mf_startup()?;
        let (_, _, width, height, _) = find_adapter_and_monitor(config.output_idx)?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("Failed to bind native video TCP socket: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed to read video TCP port: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Failed to set video socket nonblocking: {e}"))?;

        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<String, String>>(1);
        let thread_stop = Arc::clone(&stop_flag);
        let error_slot = Arc::new(Mutex::new(None));
        let err_clone = Arc::clone(&error_slot);
        let fps = config.fps.clamp(15, 120);

        let handle = thread::Builder::new()
            .name("clipper-native-wgc".to_string())
            .spawn(move || {
                let _com = ComThreadGuard::init();
                let _timer = HighResTimerGuard::acquire();

                let setup = (|| -> Result<_, String> {
                    let (adapter, hmon, w, h, vendor_id) = find_adapter_and_monitor(config.output_idx)?;
                    let (device, context) = create_d3d11_device_for_adapter(&adapter)?;
                    let dxgi_device: IDXGIDevice = device.cast().map_err(|e| e.to_string())?;
                    let winrt_insp = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
                        .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice failed: {e}"))?;
                    let winrt_device: IDirect3DDevice = winrt_insp.cast().map_err(|e| e.to_string())?;

                    let item = create_capture_item_for_monitor(hmon)?;
                    let size = SizeInt32 {
                        Width: w as i32,
                        Height: h as i32,
                    };
                    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                        &winrt_device,
                        DirectXPixelFormat::B8G8R8A8UIntNormalized,
                        3,
                        size,
                    )
                    .map_err(|e| format!("CreateFreeThreaded failed: {e}"))?;

                    let session: GraphicsCaptureSession = frame_pool
                        .CreateCaptureSession(&item)
                        .map_err(|e| format!("CreateCaptureSession failed: {e}"))?;
                    let _ = session.SetIsCursorCaptureEnabled(config.draw_mouse);
                    let _ = session.SetIsBorderRequired(false);

                    let shared_bgra = create_bgra_texture(&device, w, h)?;
                    let nv12_ring = vec![
                        create_nv12_texture(&device, w, h)?,
                        create_nv12_texture(&device, w, h)?,
                        create_nv12_texture(&device, w, h)?,
                    ];
                    let converter = VideoColorConverter::new(
                        &device,
                        &context,
                        w,
                        h,
                        fps,
                        &shared_bgra,
                        &nv12_ring,
                    )?;
                    let enc = HardwareH264Encoder::new(
                        &device,
                        vendor_id,
                        w,
                        h,
                        fps,
                        config.segment_duration_secs,
                        config.quality_profile,
                    )?;

                    let frame_lock = Arc::new(Mutex::new((context.clone(), shared_bgra.clone())));
                    let frame_seq = Arc::new(AtomicU64::new(0));
                    let lock_cb = Arc::clone(&frame_lock);
                    let seq_cb = Arc::clone(&frame_seq);
                    let err_cb = Arc::clone(&err_clone);
                    let stop_cb = Arc::clone(&thread_stop);

                    let token = frame_pool
                        .FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, windows::core::IInspectable>::new(
                            move |pool_opt, _| {
                                if let Some(pool) = pool_opt.as_ref() {
                                    if let Ok(frame) = pool.TryGetNextFrame() {
                                        if let Ok(surface) = frame.Surface() {
                                            if let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>() {
                                                if let Ok(tex) = unsafe { access.GetInterface::<ID3D11Texture2D>() } {
                                                    let mut td = D3D11_TEXTURE2D_DESC::default();
                                                    unsafe { tex.GetDesc(&mut td) };
                                                    if td.Width == w && td.Height == h {
                                                        if let Ok(guard) = lock_cb.lock() {
                                                            unsafe {
                                                                guard.0.CopyResource(&guard.1, &tex);
                                                                guard.0.Flush();
                                                            }
                                                            seq_cb.fetch_add(1, Ordering::Release);
                                                        }
                                                    } else if !stop_cb.swap(true, Ordering::SeqCst) {
                                                        if let Ok(mut slot) = err_cb.lock() {
                                                            *slot = Some(format!(
                                                                "format changed: capture resolution changed from {w}x{h} to {}x{}",
                                                                td.Width, td.Height
                                                            ));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        let _ = frame.Close();
                                    }
                                }
                                Ok(())
                            },
                        ))
                        .map_err(|e| format!("FrameArrived registration failed: {e}"))?;

                    session
                        .StartCapture()
                        .map_err(|e| format!("StartCapture failed: {e}"))?;

                    Ok((
                        context,
                        frame_pool,
                        session,
                        token,
                        nv12_ring,
                        converter,
                        enc,
                        frame_lock,
                        frame_seq,
                    ))
                })();

                let (
                    context,
                    frame_pool,
                    session,
                    token,
                    nv12_ring,
                    converter,
                    enc,
                    frame_lock,
                    frame_seq,
                ) = match setup {
                    Ok(v) => {
                        let _ = ready_tx.send(Ok(v.6.friendly_name.clone()));
                        v
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.clone()));
                        if let Ok(mut slot) = err_clone.lock() {
                            *slot = Some(e);
                        }
                        return;
                    }
                };

                // Wait for FFmpeg muxer TCP connection (up to 10s).
                let accept_deadline = Instant::now() + Duration::from_secs(10);
                let mut stream = loop {
                    if thread_stop.load(Ordering::Relaxed) || Instant::now() >= accept_deadline {
                        let _ = frame_pool.RemoveFrameArrived(token);
                        let _ = session.Close();
                        let _ = frame_pool.Close();
                        return;
                    }
                    match listener.accept() {
                        Ok((s, _)) => break s,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => {
                            if let Ok(mut slot) = err_clone.lock() {
                                *slot = Some(format!("Video TCP accept failed: {e}"));
                            }
                            let _ = frame_pool.RemoveFrameArrived(token);
                            let _ = session.Close();
                            let _ = frame_pool.Close();
                            return;
                        }
                    }
                };
                drop(listener);
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

                // Wait briefly for the first WGC frame to arrive.
                let first_deadline = Instant::now() + Duration::from_secs(2);
                while frame_seq.load(Ordering::Acquire) == 0
                    && !thread_stop.load(Ordering::Relaxed)
                    && Instant::now() < first_deadline
                {
                    thread::sleep(Duration::from_millis(2));
                }

                let start_instant = Instant::now();
                let dur_100ns = (10_000_000i64) / (fps as i64);
                let mut frame_idx: u64 = 0;
                let mut nv12_slot: usize = 0;
                let mut encoded_frames: u64 = 0;
                let mut ts_muxer = MpegTsVideoMuxer::new();
                let keyframe_interval = (fps.max(1) * config.segment_duration_secs.max(1)) as u64;

                let wait_and_submit = |idx: &mut u64, slot: &mut usize| -> Result<(), String> {
                    let target_ns = (*idx as u128) * 1_000_000_000u128 / (fps as u128);
                    let target_at = start_instant + Duration::from_nanos(target_ns as u64);
                    while !thread_stop.load(Ordering::Relaxed) {
                        let now = Instant::now();
                        if now >= target_at {
                            break;
                        }
                        let rem = target_at - now;
                        if rem > Duration::from_millis(2) {
                            thread::sleep(rem - Duration::from_millis(1));
                        } else {
                            std::hint::spin_loop();
                        }
                    }
                    if thread_stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }

                    // Zero-copy GPU BGRA -> NV12 BT.709 conversion.
                    if let Ok(_guard) = frame_lock.lock() {
                        converter.convert_to_slot(*slot)?;
                        unsafe {
                            context.Flush();
                        }
                    }

                    if *idx % keyframe_interval == 0 {
                        enc.force_keyframe();
                    }
                    let sample_time = ((*idx as i128) * 10_000_000i128 / (fps as i128)) as i64;
                    enc.submit_texture(&nv12_ring[*slot], sample_time, dur_100ns)?;
                    *idx += 1;
                    *slot = (*slot + 1) % nv12_ring.len();
                    Ok(())
                };

                if let Some(ref ev_gen) = enc.event_gen {
                    while !thread_stop.load(Ordering::Relaxed) {
                        let event = match unsafe { ev_gen.GetEvent(Default::default()) } {
                            Ok(ev) => ev,
                            Err(e) => {
                                if let Ok(mut slot) = err_clone.lock() {
                                    *slot = Some(format!("MFT GetEvent failed: {e}"));
                                }
                                break;
                            }
                        };
                        let ev_type = unsafe { event.GetType() }.unwrap_or_default();
                        if thread_stop.load(Ordering::Relaxed) {
                            break;
                        }
                        if ev_type == METransformNeedInput.0 as u32 {
                            if let Err(e) = wait_and_submit(&mut frame_idx, &mut nv12_slot) {
                                if let Ok(mut slot) = err_clone.lock() {
                                    *slot = Some(e);
                                }
                                break;
                            }
                        } else if ev_type == METransformHaveOutput.0 as u32 {
                            let pts_90k = encoded_frames * 90_000 / u64::from(fps.max(1));
                            match enc.drain_output(&mut ts_muxer, &mut stream, pts_90k) {
                                Ok(n) => {
                                    if n > 0 {
                                        encoded_frames += 1;
                                    }
                                }
                                Err(e) => {
                                    if let Ok(mut slot) = err_clone.lock() {
                                        *slot = Some(e);
                                    }
                                    break;
                                }
                            }
                        }
                    }
                } else {
                    while !thread_stop.load(Ordering::Relaxed) {
                        if let Err(e) = wait_and_submit(&mut frame_idx, &mut nv12_slot) {
                            if let Ok(mut slot) = err_clone.lock() {
                                *slot = Some(e);
                            }
                            break;
                        }
                        let pts_90k = encoded_frames * 90_000 / u64::from(fps.max(1));
                        match enc.drain_output(&mut ts_muxer, &mut stream, pts_90k) {
                            Ok(n) => {
                                if n > 0 {
                                    encoded_frames += 1;
                                }
                            }
                            Err(e) => {
                                if let Ok(mut slot) = err_clone.lock() {
                                    *slot = Some(e);
                                }
                                break;
                            }
                        }
                    }
                }

                let elapsed_s = start_instant.elapsed().as_secs_f64().max(0.001);
                let unique_wgc = frame_seq.load(Ordering::Relaxed);
                crate::logger::info(&format!(
                    "Native WGC capture stopped: submitted={frame_idx} encoded={encoded_frames} wgc_events={unique_wgc} elapsed={elapsed_s:.2}s submit_fps={:.1} enc_fps={:.1}",
                    frame_idx as f64 / elapsed_s,
                    encoded_frames as f64 / elapsed_s,
                ));

                let _ = frame_pool.RemoveFrameArrived(token);
                let _ = session.Close();
                let _ = frame_pool.Close();
            })
            .map_err(|e| format!("Failed to spawn native capture thread: {e}"))?;

        let encoder_name = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "Timed out initializing native WGC capture.".to_string())??;

        Ok(NativeVideoBridge {
            url: format!("tcp://127.0.0.1:{port}"),
            width,
            height,
            fps,
            encoder_name,
            handle: Some(handle),
            stop_flag,
            error_slot,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn start_native_capture_bridge(
        _config: NativeCaptureConfig,
        _stop_flag: Arc<AtomicBool>,
    ) -> Result<NativeVideoBridge, String> {
        Err("Native WGC capture is only supported on Windows.".to_string())
    }
}

pub fn start_native_capture_bridge(
    config: NativeCaptureConfig,
    stop_flag: Arc<AtomicBool>,
) -> Result<NativeVideoBridge, String> {
    imp::start_native_capture_bridge(config, stop_flag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpeg_ts_muxer_emits_aligned_packets_with_valid_pts_and_crc() {
        let mut mux = MpegTsVideoMuxer::new();
        let mut out = Vec::new();
        let fake_idr = [0u8, 0, 0, 1, 0x67, 0x42, 0x00, 0x1F, 0, 0, 0, 1, 0x65, 0x88];
        mux.write_frame(&mut out, &fake_idr, 1500, true).unwrap();
        assert_eq!(out.len() % 188, 0);
        // First packet = PAT (PID 0), second = PMT (PID 0x1000), third = Video IDR (PID 0x0100)
        assert_eq!(out[0], 0x47);
        assert_eq!(((out[1] as u16 & 0x1F) << 8) | out[2] as u16, 0x0000);
        assert_eq!(out[188], 0x47);
        assert_eq!(((out[189] as u16 & 0x1F) << 8) | out[190] as u16, 0x1000);
        assert_eq!(out[376], 0x47);
        assert_eq!(((out[377] as u16 & 0x1F) << 8) | out[378] as u16, 0x0100);
        assert_eq!(MpegTsVideoMuxer::encode_pts(0), [0x21, 0x00, 0x01, 0x00, 0x01]);
        assert!(MpegTsVideoMuxer::is_annex_b_idr(&fake_idr));
        assert!(!MpegTsVideoMuxer::is_annex_b_idr(&[0, 0, 0, 1, 0x41, 0x9A]));
    }

    #[test]
    fn computes_monotonic_mf_bitrates_for_fps_and_quality() {
        let (avg_30, max_30, _) = compute_mf_bitrates_bps((2560, 1440), 30, QualityProfile::High);
        let (avg_60, max_60, _) = compute_mf_bitrates_bps((2560, 1440), 60, QualityProfile::High);
        let (avg_90, max_90, _) = compute_mf_bitrates_bps((2560, 1440), 90, QualityProfile::High);
        let (avg_120, max_120, _) = compute_mf_bitrates_bps((2560, 1440), 120, QualityProfile::High);
        assert!(avg_30 < avg_60 && avg_60 < avg_90 && avg_90 < avg_120);
        assert!(max_30 < max_60 && max_60 < max_90 && max_90 < max_120);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Live hardware WGC + MFT benchmark"]
    fn live_wgc_mft_benchmark_60_90_120() {
        let ffmpeg = crate::ffmpeg::resolve_sidecar_path().expect("sidecar ffmpeg");
        for fps in [60u32, 90, 120] {
            let stop = Arc::new(AtomicBool::new(false));
            let mut bridge = start_native_capture_bridge(
                NativeCaptureConfig {
                    output_idx: 0,
                    fps,
                    segment_duration_secs: 1,
                    quality_profile: QualityProfile::High,
                    draw_mouse: true,
                },
                Arc::clone(&stop),
            )
            .expect("native capture bridge start");

            let out = std::env::temp_dir().join(format!("clipper_wgc_bench_{fps}.mp4"));
            let mut cmd = std::process::Command::new(&ffmpeg);
            cmd.args([
                "-hide_banner",
                "-loglevel",
                "warning",
                "-y",
                "-analyzeduration",
                "200000",
                "-probesize",
                "524288",
                "-f",
                "mpegts",
                "-i",
                bridge.url(),
                "-c:v",
                "copy",
                "-bsf:v",
                "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0:aud=insert",
                "-t",
                "4",
                "-movflags",
                "+faststart",
            ])
            .arg(&out);
            let t0 = Instant::now();
            let status = cmd.status().expect("ffmpeg mux");
            let wall = t0.elapsed().as_secs_f64();
            bridge.stop();
            let err = bridge.take_error();
            let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
            let probe = std::process::Command::new(&ffmpeg)
                .args(["-hide_banner", "-i"])
                .arg(&out)
                .args(["-vf", "showinfo", "-an", "-f", "null", "-"])
                .output()
                .expect("probe");
            let p_err = String::from_utf8_lossy(&probe.stderr);
            let i_count = p_err.matches("type:I").count();
            let p_count = p_err.matches("type:P").count();
            let total_f = i_count + p_count;
            let color_line = p_err.lines().find(|l| l.contains("Stream #0:0")).unwrap_or("");
            println!(
                "WGC_BENCH fps={fps} enc='{}' res={}x{} wall={wall:.2}s frames={total_f} (I={i_count}, P={p_count}) eff_fps={:.1} bytes={size} err={err:?}\n  {color_line}",
                bridge.encoder_name(),
                bridge.width(),
                bridge.height(),
                total_f as f64 / 4.0,
            );
            assert!(status.success(), "ffmpeg mux failed for {fps} fps");
            assert!(size > 10_000, "output too small for {fps} fps");
            assert!(total_f >= (fps * 3) as usize, "too few frames for {fps} fps: {total_f}");
            let _ = std::fs::remove_file(&out);
        }
    }
}
