#define NOMINMAX
#include <windows.h>
#include <mmsystem.h>
#include <vector>
#include <algorithm>
extern "C" {
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/display.h>
#include <libswscale/swscale.h>
#include <libswresample/swresample.h>
}

namespace preview {
struct Stream {
    AVFormatContext *fmt = nullptr;
    AVCodecContext *dec = nullptr;
    AVPacket *pkt = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();
    int index = -1;
    bool eof = false;
    ~Stream() {
        av_frame_free(&frame);
        av_packet_free(&pkt);
        avcodec_free_context(&dec);
        avformat_close_input(&fmt);
    }
    bool open(const char *path, AVMediaType type) {
        AVDictionary *opts = nullptr;
        av_dict_set(&opts, "protocol_whitelist", "file", 0);
        av_dict_set(&opts, "format_whitelist", "mp3,flac,wav,aac,mov,mp4,m4a,3gp,3g2,mj2,ogg,asf,matroska,webm,heif,avif,ico", 0);
        int result = avformat_open_input(&fmt, path, nullptr, &opts);
        av_dict_free(&opts);
        if (result < 0 || avformat_find_stream_info(fmt,nullptr)<0) return false;
        const AVCodec *codec = nullptr;
        index = av_find_best_stream(fmt,type,-1,-1,&codec,0);
        if (index<0 || !codec) return false;
        // ICO often orders images smallest first. Prefer the largest usable stream.
        if (type==AVMEDIA_TYPE_VIDEO && !strcmp(fmt->iformat->name,"ico")) {
            int64_t area=0;
            for (unsigned i=0;i<fmt->nb_streams;i++) {
                auto p=fmt->streams[i]->codecpar;
                int64_t size=int64_t(p->width)*p->height;
                auto candidate=avcodec_find_decoder(p->codec_id);
                if (candidate && size>area) { area=size; index=i; codec=candidate; }
            }
        }
        dec = avcodec_alloc_context3(codec);
        if (!dec || avcodec_parameters_to_context(dec,fmt->streams[index]->codecpar)<0) return false;
        dec->max_pixels = 160000000;
        return avcodec_open2(dec,codec,nullptr)>=0;
    }
    bool next() {
        while (true) {
            int rc = avcodec_receive_frame(dec,frame);
            if (!rc) return true;
            if (rc!=AVERROR(EAGAIN) || eof) return false;
            while (true) {
                if (av_read_frame(fmt,pkt)<0) {
                    eof = true;
                    avcodec_send_packet(dec,nullptr);
                    break;
                }
                bool take = pkt->stream_index==index;
                if (take) rc = avcodec_send_packet(dec,pkt);
                av_packet_unref(pkt);
                if (take && rc>=0) break;
            }
        }
    }
};

extern "C" bool still(const char *path, void *ctx, unsigned char *(*allocate)(void*,int,int,int)) {
    Stream s;
    if (!s.open(path,AVMEDIA_TYPE_VIDEO) || !s.next()) return false;
    auto f = s.frame;
    int w=f->width,h=f->height;
    if (w<=0 || h<=0 || int64_t(w)*h>160000000) return false;
    auto sw = sws_getContext(w,h,(AVPixelFormat)f->format,w,h,AV_PIX_FMT_RGBA,SWS_BILINEAR,nullptr,nullptr,nullptr);
    if (!sw) return false;
    auto par=s.fmt->streams[s.index]->codecpar;
    auto side=av_packet_side_data_get(par->coded_side_data,par->nb_coded_side_data,AV_PKT_DATA_DISPLAYMATRIX);
    int angle=0;
    if (side && side->size>=36) angle=(int)-av_display_rotation_get((const int32_t*)side->data);
    unsigned char *out[]={allocate(ctx,w,h,angle),nullptr,nullptr,nullptr};
    int stride[]={4*w,0,0,0};
    int rows=sws_scale(sw,f->data,f->linesize,0,h,out,stride);
    sws_freeContext(sw);
    return rows==h;
}

struct Audio : Stream {
    SwrContext *swr=nullptr;
    HWAVEOUT wave=nullptr;
    WAVEHDR headers[5]={};
    std::vector<short> buffers[5];
    int slot=0;
    double pos=0;
    ~Audio(){
        if (wave) {
            waveOutReset(wave);
            for (auto &h:headers) if(h.dwFlags&WHDR_PREPARED) waveOutUnprepareHeader(wave,&h,sizeof h);
            waveOutClose(wave);
        }
        swr_free(&swr);
    }
    bool init(const char *path,bool silent){
        if(!open(path,AVMEDIA_TYPE_AUDIO)) return false;
        AVChannelLayout stereo=AV_CHANNEL_LAYOUT_STEREO;
        if(swr_alloc_set_opts2(&swr,&stereo,AV_SAMPLE_FMT_S16,48000,&dec->ch_layout,dec->sample_fmt,dec->sample_rate,0,nullptr)<0 || swr_init(swr)<0) return false;
        if(silent)return true;
        WAVEFORMATEX f={WAVE_FORMAT_PCM,2,48000,192000,4,16,0};
        return waveOutOpen(&wave,WAVE_MAPPER,&f,0,0,CALLBACK_NULL)==MMSYSERR_NOERROR;
    }
};
extern "C" Audio *audio_open(const char *path,const unsigned char **cover,int *len,bool silent){
    auto a=new Audio;
    if (!a->init(path,silent)) {delete a;return nullptr;}
    for(unsigned i=0;i<a->fmt->nb_streams;i++){
        auto &pic=a->fmt->streams[i]->attached_pic;
        if(pic.size>0 && pic.size<32000000){*cover=pic.data;*len=pic.size;break;}
    }
    return a;
}
extern "C" void audio_close(Audio *a){delete a;}
extern "C" void audio_pause(Audio *a,bool pause){if(pause)waveOutPause(a->wave);else waveOutRestart(a->wave);}
extern "C" void audio_seek(Audio *a,int seconds){
    double t=std::max(0.,a->pos+seconds);
    if(a->fmt->duration>0)t=std::min(t,a->fmt->duration/1e6);
    if(av_seek_frame(a->fmt,-1,(int64_t)(t*1e6),AVSEEK_FLAG_BACKWARD)<0)return;
    waveOutReset(a->wave);
    avcodec_flush_buffers(a->dec);
    swr_init(a->swr);
    a->eof=false;a->pos=t;
}
extern "C" int audio_step(Audio *a,float *levels){
    auto &h=a->headers[a->slot];
    if(h.dwFlags&WHDR_INQUEUE) return 0;
    if(h.dwFlags&WHDR_PREPARED)waveOutUnprepareHeader(a->wave,&h,sizeof h);
    if(!a->next()){
        for(auto &b:a->headers)if(b.dwFlags&WHDR_INQUEUE)return 0;
        return -1;
    }
    auto &b=a->buffers[a->slot];
    auto f=a->frame;
    int cap=swr_get_out_samples(a->swr,f->nb_samples);
    if(cap<=0 || cap>4000000)return -2;
    b.resize(cap*2);
    auto dst=(uint8_t*)b.data();
    int n=swr_convert(a->swr,&dst,cap,(const uint8_t**)f->extended_data,f->nb_samples);
    if(n<=0)return n<0?-2:0;
    for(int i=0;i<n;i++){
        int k=i*96/n;
        levels[k]=std::max(levels[k],std::abs((int)b[i*2])/32768.f);
    }
    if(!a->wave)return 1;
    a->pos+=n/48000.;
    h={};h.lpData=(char*)dst;h.dwBufferLength=n*4;
    if(waveOutPrepareHeader(a->wave,&h,sizeof h)||waveOutWrite(a->wave,&h,sizeof h))return -2;
    a->slot=(a->slot+1)%5;
    return 1;
}


} // namespace preview

#include <shellapi.h>
#include <shlobj.h>
#include <dxgi1_4.h>
#include <wrl/client.h>
extern "C" uint64_t free_memory(){
    MEMORYSTATUSEX mem={sizeof(mem)};
    GlobalMemoryStatusEx(&mem);
    return mem.ullAvailPhys;
}
extern "C" uint64_t cache_budget(){
    uint64_t available=2048ull<<20;
    using Microsoft::WRL::ComPtr;
    ComPtr<IDXGIFactory1> factory;
    if(SUCCEEDED(CreateDXGIFactory1(IID_PPV_ARGS(&factory)))){
        uint64_t best=0;
        for(UINT i=0;;i++){
            ComPtr<IDXGIAdapter1> adapter;
            if(FAILED(factory->EnumAdapters1(i,&adapter)))break;
            DXGI_ADAPTER_DESC1 desc={};
            ComPtr<IDXGIAdapter3> a;
            DXGI_QUERY_VIDEO_MEMORY_INFO info={};
            if(SUCCEEDED(adapter->GetDesc1(&desc)) && desc.DedicatedVideoMemory>best &&
                SUCCEEDED(adapter.As(&a)) && SUCCEEDED(a->QueryVideoMemoryInfo(0,DXGI_MEMORY_SEGMENT_GROUP_LOCAL,&info))){
                best=desc.DedicatedVideoMemory;
                available=info.Budget-std::min(info.CurrentUsage,info.Budget);
            }
        }
    }
    return std::min<uint64_t>(free_memory()/8,available/8);
}

// Request only the association icon, never a shell thumbnail or the actual file.
extern "C" bool type_icon(const wchar_t *suffix,bool folder,BYTE *rgba){
    auto hr=CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED);
    SHFILEINFOW info={};
    SHGetFileInfoW(suffix,folder?FILE_ATTRIBUTE_DIRECTORY:FILE_ATTRIBUTE_NORMAL,&info,sizeof info,
                   SHGFI_USEFILEATTRIBUTES|SHGFI_ICON|SHGFI_LARGEICON);
    if(!info.hIcon){
        SHSTOCKICONINFO stock={sizeof(stock)};
        if(SUCCEEDED(SHGetStockIconInfo(folder?SIID_FOLDER:SIID_DOCNOASSOC,SHGSI_ICON|SHGSI_LARGEICON,&stock)))
            info.hIcon=stock.hIcon;
    }
    if(SUCCEEDED(hr))CoUninitialize();
    if(!info.hIcon)return false;
    BITMAPINFO b={};
    b.bmiHeader={sizeof(BITMAPINFOHEADER),64,-64,1,32,BI_RGB};
    HDC dc=CreateCompatibleDC(nullptr);
    BYTE *data=nullptr;
    auto bmp=CreateDIBSection(dc,&b,DIB_RGB_COLORS,(void**)&data,nullptr,0);
    bool ok=false;
    if(bmp && dc){
        auto old=SelectObject(dc,bmp);
        for(int i=0;i<4096;i++)((DWORD*)data)[i]=0xff111217;
        ok=DrawIconEx(dc,0,0,info.hIcon,64,64,0,nullptr,DI_NORMAL);
        GdiFlush();
        for(int i=0;i<16384;i+=4){
            rgba[i]=data[i+2];rgba[i+1]=data[i+1];rgba[i+2]=data[i];rgba[i+3]=255;
        }
        SelectObject(dc,old);
    }
    if(bmp)DeleteObject(bmp);
    if(dc)DeleteDC(dc);
    DestroyIcon(info.hIcon);
    return ok;
}
