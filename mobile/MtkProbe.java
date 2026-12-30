import android.graphics.SurfaceTexture;
import android.media.MediaCodec;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.SystemClock;
import android.view.Surface;
import java.io.File;
import java.io.FileInputStream;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import org.json.JSONObject;

/** Decode to a normal Surface, independently of ImageReader, Gallery and Vulkan. */
public final class MtkProbe {
    private static void decode(File file, JSONObject row) throws Exception {
        MediaExtractor extractor = new MediaExtractor();
        HandlerThread thread = new HandlerThread("SurfaceCallback");
        SurfaceTexture texture = null;
        Surface surface = null;
        MediaCodec codec = null;
        try (FileInputStream input = new FileInputStream(file)) {
            extractor.setDataSource(input.getFD());
            MediaFormat track = null;
            for (int i = 0; i < extractor.getTrackCount(); i++) {
                MediaFormat fmt = extractor.getTrackFormat(i);
                if (MediaFormat.MIMETYPE_VIDEO_HEVC.equals(fmt.getString(MediaFormat.KEY_MIME))) {
                    extractor.selectTrack(i);
                    track = fmt;
                    break;
                }
            }
            if (track == null) return;
            JSONObject sps = new JSONObject();
            HevcProbe.hevcDepth(track.getByteBuffer("csd-0"), sps);
            row.put("sps", sps).put("operating_rate", track.containsKey(MediaFormat.KEY_OPERATING_RATE)
                            ? track.getNumber(MediaFormat.KEY_OPERATING_RATE) : JSONObject.NULL)
                    .put("vendor_keys", track.getKeys().stream().filter(k -> k.startsWith("vendor.")).count());
            row.put("stage", "surface");
            thread.start();
            CountDownLatch arrived = new CountDownLatch(1);
            texture = new SurfaceTexture(false);
            texture.setOnFrameAvailableListener(t -> arrived.countDown(), new Handler(thread.getLooper()));
            surface = new Surface(texture);
            row.put("stage", "create");
            codec = MediaCodec.createByCodecName("c2.mtk.hevc.decoder");
            var info = codec.getCodecInfo();
            if (!info.isHardwareAccelerated() || info.isSoftwareOnly()) throw new IllegalStateException();
            row.put("codec", info.getName()).put("format_supported",
                    info.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_HEVC).isFormatSupported(track));
            row.put("stage", "configure");
            codec.configure(track, surface, null, 0);
            row.put("stage", "start");
            codec.start();
            row.put("stage", "decode");
            MediaCodec.BufferInfo frame = new MediaCodec.BufferInfo();
            long until = SystemClock.elapsedRealtime() + 4000;
            boolean eos = false;
            while (SystemClock.elapsedRealtime() < until) {
                int slot = eos ? -1 : codec.dequeueInputBuffer(2000);
                if (slot >= 0) {
                    int size = extractor.readSampleData(codec.getInputBuffer(slot), 0);
                    eos = size < 0;
                    codec.queueInputBuffer(slot, 0, Math.max(0, size), eos ? 0 : extractor.getSampleTime(),
                            eos ? MediaCodec.BUFFER_FLAG_END_OF_STREAM : 0);
                    if (!eos) extractor.advance();
                }
                int out = codec.dequeueOutputBuffer(frame, 2000);
                if (out < 0) continue;
                boolean display = frame.size > 0 && (frame.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0;
                codec.releaseOutputBuffer(out, display);
                if (display) {
                    row.put("stage", "delivery").put("pts_us", frame.presentationTimeUs);
                    if (arrived.await(2, TimeUnit.SECONDS)) row.put("stage", "frame_available");
                    break;
                }
                if ((frame.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) break;
            }
        } finally {
            if (codec != null) codec.release();
            if (surface != null) surface.release();
            if (texture != null) texture.release();
            thread.quitSafely();
            extractor.release();
        }
    }

    public static void main(String[] args) throws Exception {
        JSONObject row = new JSONObject().put("stage", "input");
        try {
            decode(HevcProbe.entries(args[0])[Integer.parseInt(args[1])], row);
        } catch (MediaCodec.CodecException e) {
            row.put("status", e.getErrorCode()).put("transient", e.isTransient());
        } catch (Exception e) {
            row.put("error", e.getClass().getSimpleName());
        }
        System.out.println(row);
    }
}
