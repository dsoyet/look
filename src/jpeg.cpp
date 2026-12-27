#define NOMINMAX
#include <windows.h>
#include <wincodec.h>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;

// Let the Windows JPEG codec perform reduced-IDCT decoding at 1/2, 1/4 or
// 1/8 scale. Only the requested rectangle crosses the FFI boundary.
extern "C" bool read_jpeg(const wchar_t *path, UINT width, UINT height,
                          WICRect rect, BYTE *dst) {
    struct Apartment {
        HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
        ~Apartment() { if (SUCCEEDED(hr)) CoUninitialize(); }
    } apartment;
    ComPtr<IWICImagingFactory> factory;
    ComPtr<IWICBitmapDecoder> decoder;
    ComPtr<IWICBitmapFrameDecode> frame;
    ComPtr<IWICFormatConverter> convert;
    ComPtr<IWICBitmapScaler> scaler;
    if (FAILED(CoCreateInstance(CLSID_WICImagingFactory, nullptr,
                                CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&factory))) ||
        FAILED(factory->CreateDecoderFromFilename(path, &GUID_VendorMicrosoft, GENERIC_READ,
                                                WICDecodeMetadataCacheOnDemand, &decoder)) ||
        FAILED(decoder->GetFrame(0, &frame)) ||
        FAILED(factory->CreateFormatConverter(&convert))) return false;
    UINT w, h;
    if (FAILED(frame->GetSize(&w, &h))) return false;
    IWICBitmapSource *src = frame.Get();
    if (w != width || h != height) {
        if (FAILED(factory->CreateBitmapScaler(&scaler)) ||
            FAILED(scaler->Initialize(src, width, height, WICBitmapInterpolationModeFant)))
            return false;
        src = scaler.Get();
    }
    if (FAILED(convert->Initialize(src, GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone,
                                   nullptr, 0, WICBitmapPaletteTypeCustom))) return false;
    return SUCCEEDED(convert->CopyPixels(&rect, rect.Width * 4,
                                         rect.Width * rect.Height * 4, dst));
}
