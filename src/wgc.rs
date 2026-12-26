//! Windows Graphics Capture: le immagini di uno schermo o di una finestra arrivano già pronte dalla scheda video.

use video::Frame;
use windows::core::{factory, Error, Interface, Result};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

pub struct Wgc {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    /// Copia leggibile dalla CPU, riusata finché le misure non cambiano.
    copy: Option<(u32, u32, ID3D11Texture2D)>,
}

fn device() -> Result<ID3D11Device> {
    let mut last = Error::empty();
    for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        // SAFETY: `device` vive per tutta la chiamata.
        let made = unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        match (made, device) {
            (Ok(()), Some(d)) => return Ok(d),
            (Err(e), _) => last = e,
            _ => {}
        }
    }
    Err(last)
}

impl Wgc {
    pub fn monitor(id: u32) -> Result<Wgc> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: un identificativo non più valido dà errore, non viene letto come puntatore.
        Self::start(unsafe { interop.CreateForMonitor(HMONITOR(id as i32 as isize as _))? })
    }

    pub fn window(id: u32) -> Result<Wgc> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: come sopra.
        Self::start(unsafe { interop.CreateForWindow(HWND(id as i32 as isize as _))? })
    }

    fn start(item: GraphicsCaptureItem) -> Result<Wgc> {
        let device = device()?;
        // SAFETY: chiamate COM su oggetti appena creati e tenuti vivi da `device`.
        let (context, winrt) = unsafe {
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let winrt = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?;
            (device.GetImmediateContext()?, winrt.cast::<IDirect3DDevice>()?)
        };
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&winrt, FORMAT, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        // I Windows più vecchi non li conoscono: al massimo si vede il bordo giallo.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(false);
        let wgc = Wgc { device, context, winrt, pool, session, size, copy: None };
        wgc.session.StartCapture()?;
        Ok(wgc)
    }

    /// L'immagine più recente, o None se non è cambiato nulla.
    pub fn next(&mut self) -> Result<Option<Frame>> {
        let mut newest: Option<Direct3D11CaptureFrame> = None;
        loop {
            match self.pool.TryGetNextFrame() {
                Ok(f) => {
                    if let Some(old) = newest.replace(f) {
                        old.Close()?;
                    }
                }
                // "Nessuna immagine" arriva come errore vuoto.
                Err(e) if e.code().is_ok() => break,
                Err(e) => return Err(e),
            }
        }
        let Some(shot) = newest else { return Ok(None) };
        let content = shot.ContentSize()?;
        let frame = self.read(&shot, content);
        shot.Close()?;
        if content != self.size && content.Width > 0 && content.Height > 0 {
            self.pool.Recreate(&self.winrt, FORMAT, 2, content)?;
            self.size = content;
        }
        frame
    }

    fn read(&mut self, shot: &Direct3D11CaptureFrame, content: SizeInt32) -> Result<Option<Frame>> {
        // SAFETY: le texture restano vive fino a fine funzione; si leggono solo `h` righe da `w` pixel,
        // dentro la zona mappata, prima di `Unmap`.
        unsafe {
            let source: ID3D11Texture2D = shot.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut desc);
            let (w, h) = (desc.Width.min(content.Width.max(0) as u32), desc.Height.min(content.Height.max(0) as u32));
            if w == 0 || h == 0 {
                return Ok(None);
            }
            if self.copy.as_ref().is_none_or(|c| (c.0, c.1) != (w, h)) {
                desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    BindFlags: 0,
                    MiscFlags: 0,
                    Usage: D3D11_USAGE_STAGING,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..desc
                };
                let mut made = None;
                self.device.CreateTexture2D(&desc, None, Some(&mut made))?;
                self.copy = made.map(|t| (w, h, t));
            }
            let Some((_, _, copy)) = &self.copy else { return Ok(None) };
            let area = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
            self.context.CopySubresourceRegion(copy, 0, 0, 0, 0, &source, 0, Some(&area));
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
            for y in 0..h as usize {
                let row = (map.pData as *const u8).add(y * map.RowPitch as usize);
                rgba.extend_from_slice(std::slice::from_raw_parts(row, w as usize * 4));
            }
            self.context.Unmap(copy, 0);
            rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
            Ok(Some(Frame { width: w, height: h, rgba }))
        }
    }
}

impl Drop for Wgc {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
