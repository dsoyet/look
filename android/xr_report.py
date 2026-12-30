"""Condense anonymous Quest events into comparable per-run measurements."""

import math
import re
from itertools import pairwise


def stats(values):
    a = sorted(values)
    if not a:
        return None
    return dict(
        n=len(a),
        maximum=a[-1],
        **{f"p{q}": a[math.ceil(q * len(a) / 100) - 1] for q in (50, 95, 99)},
    )


def frames(events):
    points = [
        (t, int(m.split("=")[1])) for t, _, m in events if m.startswith("M27 frame ")
    ]
    return {
        "cpu_ms": stats(
            round((b - a) / 1000, 3) for (a, _), (b, _) in pairwise(points)
        ),
        "predicted_ms": stats(
            round((b - a) / 1e6, 3) for (_, a), (_, b) in pairwise(points)
        ),
    }


def report_samples(events):
    """Pair each worker's requests and seeks without retaining its actual ID."""
    jobs = []
    current = {}
    workers = {}
    unmatched = []
    start = next(i for i, (_, _, text) in enumerate(events) if text == "Movies")
    for t, tid, text in events[start:]:
        if m := re.match(r"M27 sample index=(\d+) first=(\d+) width=(\d+)", text):
            job = {
                "worker": workers.setdefault(tid, len(workers) + 1),
                "key": list(map(int, m.groups())),
                "origin": t,
                "seeks": [],
            }
            current[tid] = job
            jobs.append(job)
            continue
        if m := re.match(r"Thumbnail cancel index=(\d+) sample=(\d+)", text):
            key = list(map(int, m.groups()))
            matches = [
                j for j in current.values() if j["key"][:2] == key and "cancel" not in j
            ]
            if len(matches) == 1:
                matches[0]["cancel"] = t - matches[0]["origin"]
            else:
                unmatched.append(key)
            continue
        if tid not in current:
            continue
        job = current[tid]
        elapsed = t - job["origin"]
        if m := re.match(r"thumb close decoded=(\d+) rendered=(\d+)", text):
            job.update(close=elapsed, decoded_count=int(m[1]), rendered=int(m[2]))
            del current[tid]
        elif text.startswith("M27 thumb "):
            name, _, value = text[10:].partition("=")
            if name == "seek":
                job["seeks"].append({"seek": elapsed, "flush": job.pop("flush", None)})
            elif name in ("submit_us", "gpu_us", "import", "acquired") and job["seeks"]:
                sample = job["seeks"][-1]
                sample[name] = elapsed
                if value:
                    sample[name + "_duration"] = int(value)
            else:
                job[name] = int(value) if value else elapsed

    def diff(sample, a, b):
        if sample.get(a) is not None and sample.get(b) is not None:
            return sample[b] - sample[a]
        return None

    sessions = []
    samples = []
    for number, j in enumerate(jobs, 1):
        first = j["key"][1]
        if "close" not in j:
            status = "open_at_end" if "extractor" in j else "no_extractor"
        elif j["rendered"] != len(j["seeks"]) or j["rendered"] < (3 if first else 1):
            status = "partial"
        else:
            status = "closed"
        sessions.append(
            [
                number,
                j["worker"],
                *j["key"],
                status,
                *[
                    j.get(k)
                    for k in (
                        "cancel",
                        "lock_us",
                        "extractor",
                        "create",
                        "configure",
                        "start",
                        "started",
                        "decoded",
                        "close",
                        "decoded_count",
                        "rendered",
                    )
                ],
            ]
        )
        for offset, sample in enumerate(j["seeks"]):
            samples.append(
                [
                    number,
                    first + offset,
                    sample["seek"],
                    diff(sample, "flush", "seek"),
                    diff(sample, "seek", "acquired"),
                    diff(sample, "seek", "import"),
                    diff(sample, "import", "submit_us"),
                    sample.get("submit_us_duration"),
                    sample.get("gpu_us_duration"),
                    diff(sample, "import", "gpu_us"),
                ]
            )
    return {
        "session_columns": [
            "id",
            "worker",
            "grid_index",
            "first_slot",
            "width",
            "status",
            "cancel_us",
            "lock_wait_us",
            "extractor_us",
            "create_us",
            "configure_us",
            "start_us",
            "started_us",
            "first_output_us",
            "close_us",
            "decoded",
            "rendered",
        ],
        "sample_columns": [
            "session",
            "slot",
            "seek_us",
            "flush_duration_us",
            "seek_to_acquire_us",
            "seek_to_import_us",
            "import_to_submit_ack_us",
            "submit_wait_us",
            "gpu_wait_us",
            "import_to_fence_us",
        ],
        "sessions": sessions,
        "samples": samples,
        "unmatched_cancel_index_slot": unmatched,
    }


def report_grid(events):
    start = next(i for i, (_, _, m) in enumerate(events) if m == "Movies")
    click = next(t for t, _, m in reversed(events[:start]) if m.startswith("Hit "))
    events = events[start:]
    counters = {}
    stages = {}
    pages = []
    seen = set()
    repeats = 0
    hits = lookups = 0
    cache_peak = active = pending = 0
    samples = 0
    decoded = 0
    page = None
    evicted = 0
    rotation = set()
    inflight = {}
    rotations = {}
    first_video = None
    decode_again = visible_imports = shared = 0
    resident = {}
    wall = True
    complete = None
    when = events[0][0]
    rotating = False
    combined = []
    allocations = []
    used_slots = {}
    union_bound = 0
    for t, tid, m in events:
        if m.startswith("M27 frame ") and complete:
            complete["next_render_ms"] = round((t - when) / 1000, 3)
            complete = None
        if m == "M27 rotate":
            rotating = True
        if m.startswith("Layout "):
            wall = False
        if match := re.match(r"M27 combined bytes=(\d+)", m):
            combined.append(int(match[1]))
        if match := re.match(r"thumb buffer format=.* bytes=(\d+)", m):
            allocations.append(int(match[1]))
        if match := re.match(r"M27 sample index=(\d+) first=(\d+) width=(\d+)", m):
            inflight[tid] = list(map(int, match.groups()))
        if match := re.match(r"M27 insert .*shared=true", m):
            shared += 1
        if wall and tid in inflight and m == "M27 thumb import":
            i, f, width = inflight[tid]
            visible_imports += 1
            decode_again += resident.get((i, f), 0) >= width
            inflight[tid][1] += 1
        if m.startswith("M27 thumb "):
            name, _, value = m[10:].partition("=")
            if value:
                stages.setdefault(name, []).append(int(value))
            else:
                counters[name] = counters.get(name, 0) + 1
        if match := re.match(r"thumb close decoded=(\d+)", m):
            decoded += int(match[1])
            counters["closed"] = counters.get("closed", 0) + 1
        if match := re.match(
            r"M27 plan rows=(\d+) page=(\d+) visible=(\d+) hits=(\d+)", m
        ):
            rows, number, count, h = map(int, match.groups())
            if rotating:
                rotating = False
                continue
            if not count:
                continue
            page = {"rows": rows, "page": number, "visible": count, "hits": h}
            pages.append(page)
            hits += h
            lookups += count
            when = t
        if match := re.match(
            r"M27 cache bytes=(\d+) budget=(\d+) active=(\d+) pending=(\d+) visible=(\d+) rows=(\d+) page=(\d+) slot=(\d+)",
            m,
        ):
            used, budget, jobs, uploads, ready, rows, number, slot = map(
                int, match.groups()
            )
            cache_peak = max(cache_peak, used)
            used_slots[slot] = used
            union_bound = max(union_bound, sum(used_slots.values()))
            active = max(active, jobs)
            pending = max(pending, uploads)
            if page and rows == page["rows"] and number == page["page"] and ready:
                ms = round((t - when) / 1000, 3)
                page.setdefault("first_ms", ms)
                if ready == page["visible"]:
                    page["complete_ms"] = ms
                    complete = page
                    page = None
        if match := re.match(r"M27 evict index=(\d+) sample=(\d+)", m):
            evicted += 1
            resident.pop(tuple(map(int, match.groups())), None)
        if match := re.match(r"Thumbnail index=(\d+) sample=(\d+) .*size=(\d+x\d+)", m):
            key = match.groups()
            resident[(int(match[1]), int(match[2]))] = int(match[3].split("x")[0])
            if not samples:
                first_video = round((t - click) / 1000, 3)
            repeats += key in seen
            seen.add(key)
            samples += 1
        if match := re.match(r"Thumbnail show index=\d+ sample=([1-9])", m):
            rotation.add(int(match[1]))
        if wall and (
            match := re.match(
                r"Thumbnail show index=(\d+) sample=(\d+) pts_us=(\d+)", m
            )
        ):
            rotations.setdefault(int(match[1]), set()).add(int(match[3]))
    elapsed = (events[-1][0] - events[0][0]) / 1e6
    return dict(
        **frames(events),
        pages=pages,
        inserted=samples,
        repeated_insertions=repeats,
        first_video_from_folder_hit_ms=first_video,
        cover_hit_fraction=round(hits / lookups, 4),
        insertions_per_second=round(samples / elapsed, 3),
        wall_imports_before_layout=visible_imports,
        imports_already_cached=decode_again,
        shared_references=shared if combined else None,
        peak_combined_bytes=max(combined, default=None),
        observed_cache_sum_upper_bytes=union_bound,
        largest_single_ahb_bytes=max(allocations, default=None),
        evictions=evicted,
        rotation_slots=sorted(rotation),
        decoded_at_close=decoded,
        thumb_stages=counters,
        elapsed_ms=round(elapsed * 1000, 3),
        peak_single_window_bytes=cache_peak,
        budget_bytes=budget,
        peak_active=active,
        peak_pending=pending,
        cover_hits=hits,
        cover_lookups=lookups,
        max_unique_shown_pts=max(map(len, rotations.values()), default=0),
        hot_turn_ms=stats(
            p["next_render_ms"]
            for p in pages[:9]
            if p["hits"] == p["visible"] and "next_render_ms" in p
        ),
        stage_us={k: stats(v) for k, v in stages.items()},
    )


def report_shared(events):
    start = max(i for i, (_, _, m) in enumerate(events) if m == "Movies")
    samples = [
        (int(m[1]), int(m[2]))
        for _, _, text in events[start:]
        if (
            m := re.match(
                r"M27 insert index=(\d+) sample=(\d+) .*shared=true slot=1", text
            )
        )
    ]
    return {
        "first_page_shared_covers": sum(i < 16 and f == 0 for i, f in samples),
        "first_page_shared_dynamic": sum(i < 16 and f > 0 for i, f in samples),
        "peak_unique_bytes": max(
            int(m[1])
            for _, _, text in events
            if (m := re.match(r"M27 combined bytes=(\d+)", text))
        ),
        "closed": any(text == "Window close slot=1" for _, _, text in events),
    }


def sequence(rows, clips):
    a, b, u, v = clips
    order = (
        [a, u, b, v, a, v, b, u, a, u] if rows == 3 else [v, b, u, a, v, a, u, b, v, b]
    )
    result = []
    for n, index in enumerate(order):
        result.append({"index": index, "cancel": False})
        if n == 7:
            result.append({"index": index, "cancel": True})
    return result


def report_play(events, attempts):
    trials = []
    for n, attempt in enumerate(attempts):
        begin = attempt["start"]
        end = attempts[n + 1]["start"] if n + 1 < len(attempts) else len(events)
        trial = {k: v for k, v in attempt.items() if k != "start"}
        start = next(
            (i for i in range(begin, end) if events[i][2] == f"Hit {trial['index']}"),
            None,
        )
        i = next(
            (
                i
                for i in range(begin, end)
                if events[i][2].startswith("Thumbnail click ")
            ),
            None,
        )
        if i is None or start is None:
            trial["failure"] = (
                "No controller hit" if start is None else "No playback request"
            )
            trials.append(trial)
            continue
        hit, render, _ = events[start]
        # Back restores the page before asynchronous retirement. Include its
        # close marker, but never borrow an event from the next video.
        end = next(
            (k for k in range(end, len(events)) if events[k][2].startswith("Hit ")),
            len(events),
        )
        data = events[start:end]
        index, sample, pts = map(int, re.findall(r"\d+", events[i][2]))
        trial["sample"] = sample
        if index != trial["index"]:
            trial["failure"] = "Wrong Grid index"
        stages = {}
        for t, tid, m in data:
            ms = round((t - hit) / 1000, 3)
            if m.startswith("M27 ") and m.split()[1] in (
                "request",
                "claimed",
                "scheduled",
                "extractor",
                "create",
                "configure",
                "start",
                "started",
                "seek",
                "decoded",
                "acquired",
                "import",
                "settled",
                "feedback",
            ):
                name = m.split()[1]
                stages.setdefault(name, ms)
                if name == "settled":
                    trial.setdefault("exact_error_us", int(m.split("=")[-1]) - pts)
                if name == "extractor":
                    trial["open_on_xr"] = tid == render
            for prefix, key in (
                ("Thumbnail cancel ", "cancel_thumb"),
                ("open mono_ns", "decoder_acquired"),
                ("AImage=1 ", "imported"),
                ("wgpu Vulkan AHB -> XR x2 frame=1 ", "recorded"),
                ("Back", "back"),
                ("Audio codec=", "audio"),
                ("Sphere rows=", "returned"),
                ("Video terminal ", "terminal"),
                ("close imported=", "closed"),
            ):
                if m.startswith(prefix):
                    stages.setdefault(key, ms)
            if m.startswith("M27 frame") and "feedback" in stages:
                stages.setdefault("feedback_upper_bound", ms)
            if (
                m.startswith("Submitted CompositionLayerProjection=true ")
                and "projection_front=true" in m
                and "recorded" in stages
            ):
                stages.setdefault("submitted", ms)
            if m.startswith("AV clock_us=") and re.search(
                r"source=(read|timestamp) played=[1-9]", m
            ):
                stages.setdefault("output_clock", ms)
            if m.startswith("wgpu Vulkan AHB -> XR x2 frame=60 "):
                stages.setdefault("draw60", ms)
            if match := re.match(r"wgpu Vulkan AHB -> XR x2 frame=1 PTS=(\d+)", m):
                trial["first_error_us"] = int(match[1]) - pts
            if match := re.match(r"M27 draw frame=2 gpu_wait_us=(\d+)", m):
                trial["gpu_fence_us"] = int(match[1])
            if match := re.match(
                r"MediaCodec=(\S+) hardware=(\d) (\S+) (\d+x\d+) .*profile=(-?\d+) .*fps=(\S+)",
                m,
            ):
                trial["track"] = match.groups()
            if match := re.match(r"buffer format=\S+ bits=(\d+)", m):
                trial["bits"] = int(match[1])
            if match := re.match(r"stream track=(\w+) queue_peak=(\d+)", m):
                trial[match[1] + "_peak_bytes"] = int(match[2])
            if match := re.match(r"seek request_us=(\d+) sync_us=(\d+)", m):
                trial.setdefault("sync_to_target_us", int(match[1]) - int(match[2]))
            if match := re.match(r"M21 execute .*flush_us=(\d+) extractor_us=(\d+)", m):
                trial.setdefault("extractor_seek_us", int(match[2]))
            if match := re.match(r"seek request_us=.* extractor_us=(\d+)", m):
                trial.setdefault("extractor_seek_us", int(match[1]))
            if match := re.match(
                r"close imported=(\d+) rendered=(\d+) decoded=(\d+) dropped=(\d+) preroll=(\d+)",
                m,
            ):
                trial["decoder"] = dict(
                    zip(
                        ("imported", "draws", "decoded", "drops", "preroll"),
                        map(int, match.groups()),
                    )
                )
            if "eye_order=0,1" in m:
                trial["stereo"] = True
            if m.startswith("M21 settle"):
                trial["seek"] = True
            if m.startswith("paused="):
                trial.setdefault("pause", []).append(int(m[7]))
        trial["ms"] = stages
        trial["intervals"] = frames(events[start - 1 : end])
        if "submitted" in stages:
            trial["startup_cpu_ms"] = frames(
                [
                    e
                    for e in events[start - 1 : end]
                    if e[0] <= hit + 1000 * stages["submitted"]
                ]
            )["cpu_ms"]
        trial["av_error_ms"] = stats(
            round(abs(int(m[1]) - int(m[2])) / 1000, 3)
            for _, _, text in data
            if (
                m := re.match(
                    r"AV clock_us=(\d+) pts_us=(\d+) paused=0 source=(?:read|timestamp) ",
                    text,
                )
            )
        )
        if "returned" in stages and "back" in stages:
            trial["back_ms"] = round(stages["returned"] - stages["back"], 3)
        if trial["cancel"]:
            if "submitted" in stages or "back_ms" not in trial:
                trial["failure"] = "Cancellation not isolated"
        elif (
            "submitted" not in stages
            or trial.get("exact_error_us") != 0
            or "draw60" not in stages
        ):
            trial["failure"] = (
                "Missing submission, exact convergence or sustained draws"
            )
        if "timeout" in trial:
            trial["failure"] = "Timeout"
        trials.append(trial)
    return trials


def summary(trials, clips):
    result = {}
    for label, indices in (("4k", clips[:2]), ("8k", clips[2:])):
        group = [t for t in trials if t["index"] in indices and not t["cancel"]]
        failures = sum("failure" in t for t in group)
        result[label] = dict(
            attempts=len(group),
            failures=failures,
            timeouts=sum("timeout" in t for t in group),
            failure_rate=failures / len(group) if group else None,
            **{
                name + "_ms": stats(
                    t["ms"][name] for t in group if name in t.get("ms", {})
                )
                for name in (
                    "submitted",
                    "settled",
                    "output_clock",
                    "draw60",
                    "feedback_upper_bound",
                    "decoder_acquired",
                )
            },
        )
    result["cancellation_ms"] = stats(
        t["back_ms"] for t in trials if t["cancel"] and "back_ms" in t
    )
    return result
