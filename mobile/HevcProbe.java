import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.util.Range;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.nio.BufferUnderflowException;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.Locale;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Read-only app_process probe. Never packaged in Look or used for playback admission. */
public final class HevcProbe {
    private static JSONArray range(Range<?> range) {
        return new JSONArray().put(range.getLower()).put(range.getUpper());
    }

    private static JSONObject capabilities() throws JSONException {
        JSONArray decoders = new JSONArray();
        for (MediaCodecInfo codec : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
            if (codec.isEncoder() || codec.isAlias() || !codec.isHardwareAccelerated()) continue;
            if (!Arrays.asList(codec.getSupportedTypes()).contains(MediaFormat.MIMETYPE_VIDEO_HEVC)) continue;
            var caps = codec.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_HEVC);
            var video = caps.getVideoCapabilities();
            JSONArray levels = new JSONArray();
            for (var p : caps.profileLevels) levels.put(new JSONArray().put(p.profile).put(p.level));
            var points = video.getSupportedPerformancePoints();
            JSONArray performance = new JSONArray();
            if (points != null) {
                for (var p : points) performance.put(p.toString());
            }
            JSONArray sizes = new JSONArray();
            for (int[] pair : new int[][] {
                    {4096, 2048}, {7680, 3840}, {7680, 4320}, {8192, 4096}, {8192, 4320}}) {
                int w = pair[0], h = pair[1];
                boolean supported = video.isSizeSupported(w, h);
                JSONObject rates = new JSONObject();
                for (int fps : new int[] {30, 48, 60}) {
                    if (fps == 48 && (w != 8192 || h != 4320)) continue;
                    rates.put(String.valueOf(fps), video.areSizeAndRateSupported(w, h, fps));
                }
                JSONObject row = new JSONObject().put("width", w).put("height", h)
                        .put("size_supported", supported).put("fps", rates);
                if (supported) row.put("fps_range", range(video.getSupportedFrameRatesFor(w, h)));
                sizes.put(row);
            }
            decoders.put(new JSONObject().put("name", codec.getName())
                    .put("width", range(video.getSupportedWidths()))
                    .put("height", range(video.getSupportedHeights()))
                    .put("alignment", new JSONArray().put(video.getWidthAlignment()).put(video.getHeightAlignment()))
                    .put("bitrate", range(video.getBitrateRange()))
                    .put("profile_levels", levels)
                    .put("performance_points", points == null ? JSONObject.NULL : performance)
                    .put("sizes", sizes));
        }
        return new JSONObject().put("decoders", decoders);
    }

    private static int ue(ByteBuffer bits) {
        int zeros = 0, value = 1;
        while (bits.get() == 0) {
            if (++zeros > 20) throw new IllegalArgumentException();
        }
        while (zeros-- > 0) value = (value << 1) | bits.get();
        return value - 1;
    }

    // MediaExtractor returns HEVC VPS/SPS/PPS in Annex B csd-0. Only inspect
    // a bounded prefix of the SPS, stopping at the next NAL start code.
    static int hevcDepth(ByteBuffer csd, JSONObject sps) throws JSONException {
        if (csd == null) return -1;
        ByteBuffer src = csd.duplicate();
        try {
            int zeros = 0;
            while (src.hasRemaining()) {
                int b = src.get() & 255;
                if (zeros >= 2 && b == 1 && (src.get(src.position()) & 0xfe) == 66) {
                    src.get();
                    if ((src.get() & 7) == 0) return -1;
                    ByteBuffer bits = ByteBuffer.allocate(2048); // One bit per byte.
                    zeros = 0;
                    while (src.hasRemaining() && bits.hasRemaining()) {
                        b = src.get() & 255;
                        if (zeros >= 2 && b == 1) break;
                        if (zeros >= 2 && b == 3) { // Emulation prevention.
                            zeros = 0;
                            continue;
                        }
                        zeros = b == 0 ? zeros + 1 : 0;
                        for (int j = 7; j >= 0; j--) bits.put((byte) ((b >> j) & 1));
                    }
                    bits.flip();
                    int layers = 4 * bits.get(4) + 2 * bits.get(5) + bits.get(6);
                    if (layers > 6) return -1;
                    int flags = 8 + 96; // SPS header, general profile_tier_level.
                    int offset = flags + (layers == 0 ? 0 : 16);
                    for (int j = 0; j < layers; j++) {
                        offset += 88 * bits.get(flags + 2 * j) + 8 * bits.get(flags + 2 * j + 1);
                    }
                    bits.position(offset);
                    if (ue(bits) > 15) return -1; // sps_seq_parameter_set_id
                    int chroma = ue(bits);
                    if (chroma > 3) return -1;
                    if (chroma == 3) bits.get();
                    int width = ue(bits), height = ue(bits);
                    if (width == 0 || height == 0) return -1;
                    if (bits.get() != 0) for (int j = 0; j < 4; j++) ue(bits);
                    int depth = 8 + ue(bits);
                    if (sps != null) {
                        sps.put("width", width).put("height", height).put("luma", depth)
                                .put("chroma", 8 + ue(bits)).put("tier", bits.get(10));
                        bits.position(11);
                        int profile = 0, level = 0;
                        for (int i = 0; i < 5; i++) profile = profile * 2 + bits.get();
                        bits.position(96);
                        for (int i = 0; i < 8; i++) level = level * 2 + bits.get();
                        sps.put("profile_idc", profile).put("level_idc", level);
                    }
                    return depth <= 16 ? depth : -1;
                }
                zeros = b == 0 ? zeros + 1 : 0;
            }
        } catch (BufferUnderflowException | IndexOutOfBoundsException | IllegalArgumentException ignored) {
            return -1;
        }
        return -1;
    }

    private static JSONObject track(File file) throws IOException, JSONException {
        MediaExtractor extractor = new MediaExtractor();
        try (FileInputStream input = new FileInputStream(file)) {
            extractor.setDataSource(input.getFD());
            for (int i = 0; i < extractor.getTrackCount(); i++) {
                MediaFormat fmt = extractor.getTrackFormat(i);
                String mime = fmt.getString(MediaFormat.KEY_MIME, "");
                if (!mime.startsWith("video/")) continue;
                boolean hevc = MediaFormat.MIMETYPE_VIDEO_HEVC.equals(mime);
                int depth = hevc ? hevcDepth(fmt.getByteBuffer("csd-0"), null) : fmt.getInteger("bit-depth", -1);
                return new JSONObject().put("mime", mime)
                        .put("width", fmt.getInteger(MediaFormat.KEY_WIDTH, 0))
                        .put("height", fmt.getInteger(MediaFormat.KEY_HEIGHT, 0))
                        .put("profile", fmt.getInteger(MediaFormat.KEY_PROFILE, -1))
                        .put("level", fmt.getInteger(MediaFormat.KEY_LEVEL, -1))
                        .put("fps", fmt.getNumber(MediaFormat.KEY_FRAME_RATE, 0))
                        .put("bit_depth", depth)
                        .put("depth_source", depth < 0 ? "unknown" : hevc ? "hevc_sps_luma" : "media_format");
            }
            return null;
        } finally {
            extractor.release();
        }
    }

    static File[] entries(String folder) throws IOException {
        if (!"Favorites".equals(folder) && !"Copy".equals(folder)) throw new IOException();
        File root = new File("/sdcard/Download", folder);
        if (Files.isSymbolicLink(root.toPath())) throw new IOException();
        File[] entries = root.listFiles(file -> !Files.isSymbolicLink(file.toPath())
                && (file.isDirectory() || file.isFile()));
        if (entries == null) throw new IOException();
        // Match the Grid's UTF-8 path order, including folders and non-video files.
        Arrays.sort(entries, (a, b) -> Arrays.compareUnsigned(
                a.getName().getBytes(StandardCharsets.UTF_8), b.getName().getBytes(StandardCharsets.UTF_8)));
        return entries;
    }

    private static JSONObject inventory() throws IOException, JSONException {
        JSONArray videos = new JSONArray();
        int unreadable = 0;
        for (String folder : new String[] {"Favorites", "Copy"}) {
            File[] entries = entries(folder);
            for (int index = 0; index < entries.length; index++) {
                File file = entries[index];
                String name = file.getName().toLowerCase(Locale.ROOT);
                if (!file.isFile() || !name.matches("(?s).*\\.(mp4|mkv|m4v|mov|webm|hevc|h265|265|m2ts)")) continue;
                JSONObject info;
                try {
                    info = track(file);
                } catch (IOException | RuntimeException | JSONException ignored) {
                    // Diagnostics from media APIs may contain the original path.
                    unreadable++;
                    continue;
                }
                if (info != null) {
                    videos.put(info.put("folder", folder).put("index", index)
                            .put("vr180", name.contains("vr180") || name.contains("180_lr") || name.contains("180_sbs")));
                }
            }
        }
        return new JSONObject().put("videos", videos).put("unreadable", unreadable);
    }

    public static void main(String[] args) {
        try {
            if (args.length == 0) System.out.println(capabilities());
            else if (args.length == 1 && "inventory".equals(args[0])) System.out.println(inventory());
            else throw new IllegalArgumentException();
        } catch (Exception e) {
            System.out.println("{\"error\":\"HEVC probe failed\"}");
            System.exit(1);
        }
    }
}
