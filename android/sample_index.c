// Read-only Quest regression probe. No paths or media bytes leave the device.
#include <dirent.h>
#include <fcntl.h>
#include <inttypes.h>
#include <media/NdkMediaExtractor.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static int visible(const struct dirent *d) {
    return strcmp(d->d_name, ".") && strcmp(d->d_name, "..") &&
           (d->d_type == DT_REG || d->d_type == DT_DIR);
}

static uint64_t be(const unsigned char *p, int n) {
    uint64_t v = 0;
    for (int i = 0; i < n; ++i)
        v = (v << 8) | p[i];
    return v;
}

// Skip payloads using box sizes. Read only the ISO movie header.
static int64_t movie_us(int fd, off_t end) {
    unsigned char b[48];
    for (off_t pos = 0, count = 0; count < 128 && pos < end; ++count) {
        if (pread(fd, b, sizeof b, pos) != sizeof b)
            break;
        uint64_t bytes = be(b, 4);
        int h = bytes == 1 ? 16 : 8;
        if (h == 16)
            bytes = be(b + 8, 8);
        if (bytes < (uint64_t)h || bytes > (uint64_t)(end - pos))
            break;
        if (!memcmp(b + 4, "moov", 4)) {
            end = pos + bytes;
            pos += h;
        } else if (!memcmp(b + 4, "mvhd", 4)) {
            int w = b[h] == 1 ? 8 : 4;
            const unsigned char *p = b + h + 4 + 2 * w;
            uint64_t scale = be(p, 4);
            return scale ? (int64_t)((__int128)be(p + 4, w) * 1000000 / scale) : -1;
        } else
            pos += bytes;
    }
    return -1;
}

static int64_t seek(AMediaExtractor *x, int64_t pts, SeekMode mode) {
    if (AMediaExtractor_seekTo(x, pts, mode) != AMEDIA_OK)
        return -1;
    if (!(AMediaExtractor_getSampleFlags(x) & AMEDIAEXTRACTOR_SAMPLE_FLAG_SYNC))
        return -1;
    return AMediaExtractor_getSampleTime(x);
}

int main(void) {
    const char *root = "/sdcard/Movies";
    struct dirent **rows = NULL;
    int count = scandir(root, &rows, visible, alphasort);
    if (count <= 25)
        return 1;
    int dir = open(root, O_RDONLY | O_DIRECTORY);
    int fd = openat(dir, rows[25]->d_name, O_RDONLY | O_NOFOLLOW);
    close(dir);
    for (int i = 0; i < count; ++i)
        free(rows[i]);
    free(rows);
    struct stat s;
    if (fd < 0 || fstat(fd, &s) || !S_ISREG(s.st_mode))
        return 2;
    AMediaExtractor *x = AMediaExtractor_new();
    if (AMediaExtractor_setDataSourceFd(x, fd, 0, s.st_size) != AMEDIA_OK)
        return 3;
    unsigned char box[16];
    printf("{\"length\":%lld,\"boxes\":[", (long long)s.st_size);
    for (off_t pos = 0, n = 0; pos + 16 < s.st_size && n < 32; ++n) {
        if (pread(fd, box, 16, pos) != 16)
            break;
        uint64_t len = be(box, 4);
        if (len == 1)
            len = be(box + 8, 8);
        printf("%s[%u,%lld,%llu]", n ? "," : "", (unsigned)be(box + 4, 4), (long long)pos,
               (unsigned long long)len);
        if (!len || len > (uint64_t)(s.st_size - pos))
            break;
        pos += len;
    }
    printf("],\"probe\":");
    int64_t duration = 0;
    for (size_t t = 0; t < AMediaExtractor_getTrackCount(x); ++t) {
        AMediaFormat *f = AMediaExtractor_getTrackFormat(x, t);
        int32_t w = 0, h = 0, profile = 0;
        const char *mime = NULL;
        int match = AMediaFormat_getString(f, "mime", &mime) && !strcmp(mime, "video/hevc") &&
                    AMediaFormat_getInt32(f, "width", &w) && w == 8192 &&
                    AMediaFormat_getInt32(f, "height", &h) && h == 4096 &&
                    AMediaFormat_getInt32(f, "profile", &profile) && profile == 2 &&
                    AMediaFormat_getInt64(f, "durationUs", &duration) && duration == 819285133;
        AMediaFormat_delete(f);
        if (!match)
            continue;
        if (AMediaExtractor_selectTrack(x, t) != AMEDIA_OK)
            return 4;
        printf("{\"m30_position\":25,\"hevc_main10_8192\":true,\"track_us\":%lld,"
               "\"movie_us\":%lld,\"first_us\":%lld,\"slots\":[",
               (long long)duration, (long long)movie_us(fd, s.st_size),
               (long long)AMediaExtractor_getSampleTime(x));
        for (int i = 0; i < 10; ++i) {
            int64_t target = duration * (2 * i + 1) / 20;
            int64_t prev = seek(x, target, AMEDIAEXTRACTOR_SEEK_PREVIOUS_SYNC);
            int64_t next = seek(x, target, AMEDIAEXTRACTOR_SEEK_NEXT_SYNC);
            int64_t closest = seek(x, target, AMEDIAEXTRACTOR_SEEK_CLOSEST_SYNC);
            printf("%s{\"target\":%lld,\"previous\":%lld,\"next\":%lld,\"closest\":%lld",
                   i ? "," : "", (long long)target, (long long)prev, (long long)next,
                   (long long)closest);
            if (i >= 7) {
                int64_t pos = duration * i / 10;
                printf(",\"sync_us\":[");
                for (int n = 0; n < 128; ++n) {
                    int64_t sync = seek(x, pos, AMEDIAEXTRACTOR_SEEK_NEXT_SYNC);
                    if (sync < pos || sync >= duration * (i + 1) / 10)
                        break;
                    printf("%s%lld", n ? "," : "", (long long)sync);
                    pos = sync + 2;
                }
                printf("]");
            }
            printf("}");
        }
        // A truncated mdat can make every seek past a particular GOP fail.
        // Locate the last accessible GOP, then inspect only its sample times.
        int64_t lo = 0, hi = duration, best = -1;
        for (int attempt = 0; attempt < 24 && lo < hi; ++attempt) {
            int64_t target = lo + (hi - lo) / 2;
            int64_t sync = seek(x, target, AMEDIAEXTRACTOR_SEEK_PREVIOUS_SYNC);
            if (sync < 0)
                hi = target;
            else {
                lo = target + 1;
                best = sync;
            }
        }
        int64_t last = -1, cursor = seek(x, best + 1, AMEDIAEXTRACTOR_SEEK_PREVIOUS_SYNC);
        printf("],\"last_sync_us\":%lld", (long long)cursor);
        int n = 0, eos = 0;
        for (; cursor >= 0 && n < 900; ++n) {
            if (cursor > last)
                last = cursor;
            if (!AMediaExtractor_advance(x)) {
                eos = 1;
                break;
            }
            cursor = AMediaExtractor_getSampleTime(x);
        }
        printf(",\"last_us\":%lld,\"eos\":%d,\"tail_steps\":%d}}\n", (long long)last, eos, n);
        AMediaExtractor_delete(x);
        close(fd);
        return 0;
    }
    return 5;
}
