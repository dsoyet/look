import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.os.Build;
import org.json.JSONArray;
import org.json.JSONObject;

// Shell-only capability probe. Never packaged in either APK.
public final class QuestCodecs {
    public static void main(String[] args) throws Exception {
        JSONArray decoders = new JSONArray();
        for (MediaCodecInfo codec : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
            if (codec.isEncoder() || codec.isAlias() || !codec.isHardwareAccelerated()) continue;
            for (String mime : codec.getSupportedTypes()) {
                if (!mime.matches("video/(avc|hevc|av01)")) continue;
                MediaCodecInfo.CodecCapabilities caps = codec.getCapabilitiesForType(mime);
                MediaCodecInfo.VideoCapabilities video = caps.getVideoCapabilities();
                JSONArray levels = new JSONArray();
                for (MediaCodecInfo.CodecProfileLevel p : caps.profileLevels) {
                    levels.put(new JSONObject().put("profile", p.profile).put("level", p.level));
                }
                JSONObject rates = new JSONObject();
                for (int[] size : new int[][]{{1920,1080}, {3840,2160}, {7680,4320}, {7680,3840}}) {
                    for (int hz : new int[]{30,60}) {
                        rates.put(size[0]+"x"+size[1]+"@"+hz, video.areSizeAndRateSupported(size[0], size[1], hz));
                    }
                }
                decoders.put(new JSONObject().put("name",codec.getName()).put("mime",mime)
                    .put("profileLevels",levels).put("sizeRate",rates)
                    .put("colorFormats",new JSONArray(caps.colorFormats)));
            }
        }
        System.out.println(new JSONObject().put("build", Build.FINGERPRINT).put("decoders", decoders));
    }
}
