"""Reduce the read-only original clip check to anonymous per-slot records."""

import re

from xr_report import frames


def fields(text):
    return {
        k: int(v) if v.lstrip("-").isdigit() else v
        for k, v in re.findall(r"(\w+)=([\w-]+)", text)
    }


def summarize(events, index):
    start = next(i for i, (_, _, m) in enumerate(events) if m == "Movies")
    end = next(
        (i for i, (_, _, m) in enumerate(events) if m == f"Hit {index}"), len(events)
    )
    page = index // 15
    trace = events[start:end]
    active = {}
    runs = []
    published = {}
    restored = {}
    fault = []
    rotated = []
    ts = trace[0][0]
    report = {"index": index, "intervals": frames(trace)}
    for t, tid, msg in trace:
        elapsed = round((t - ts) / 1000, 3)
        if msg.startswith("M27 plan ") and fields(msg).get("page") == page:
            report.setdefault("target_plan_ms", elapsed)
        if msg.startswith("M27 cache ") and fields(msg).get("page") == page:
            row = fields(msg)
            if row["visible"]:
                report.setdefault("first_visible_ms", elapsed)
            if row["visible"] == 15:
                report.setdefault("all_visible_ms", elapsed)
        if msg.startswith("M31 grid ") and "target_plan_ms" in report:
            row = fields(msg)
            if row["ready"] == row["visible"]:
                report.setdefault("page_ready_ms", elapsed)
            if row["valid"] + row["failed"] == row["target"] and row["target"]:
                report.setdefault("page_terminal_ms", elapsed)
        if msg.startswith(f"Thumbnail index={index} "):
            data = fields(msg)
            published[data["sample"]] = data["pts_us"]
            report.setdefault("target_cover_ms", elapsed)
            report["last_insert_ms"] = elapsed
        if msg.startswith(f"Thumbnail show index={index} "):
            rotated.append(fields(msg)["sample"])
        if msg.startswith(f"M30 restore index={index} "):
            row = fields(msg)
            restored[row["sample"]] = row["pts"]
        if msg.startswith(f"M31 slot index={index} "):
            fault.append(fields(msg))
            report["last_fault_ms"] = elapsed
        if msg.startswith("M27 sample "):
            spec = fields(msg)
            active.pop(tid, None)
            if spec["index"] == index:
                job = {
                    "start_ms": elapsed,
                    "start_slot": spec["first"],
                    "width": spec["width"],
                    "attempts": [],
                }
                active[tid] = job
                runs.append(job)
        if tid not in active:
            continue
        job = active[tid]
        if msg.startswith("thumb MediaCodec="):
            if (
                "hardware=1 video/hevc 8192x4096 duration_us=819285133 profile=2"
                not in msg
            ):
                raise RuntimeError("Track metadata does not match the M30 regression")
            job["hardware"] = True
        if msg.startswith("M31 request "):
            job["attempts"].append({"request": fields(msg)})
        if msg.startswith("thumb close "):
            job.update(fields(msg))
            job["close_ms"] = elapsed
            job["elapsed_ms"] = round(elapsed - job["start_ms"], 3)
            active.pop(tid)
        elif job["attempts"]:
            slot = job["attempts"][-1]
            if msg.startswith("M31 candidate "):
                slot.setdefault("candidates", []).append(fields(msg))
            elif msg.startswith(("M31 result ", "M31 seek ", "M31 gpu ")):
                slot[msg.split()[1]] = fields(msg)
            elif msg.startswith(("M27 thumb submit_us=", "M27 thumb gpu_us=")):
                slot.update(fields(msg))
    seeks = [slot["seek"] for job in runs for slot in job["attempts"] if "seek" in slot]
    report.update(
        jobs=runs,
        published=published,
        restored=restored,
        rotated=rotated[:20],
        faults=fault,
        initialized=sum("hardware" in j for j in runs),
        decoded=sum(j.get("decoded", 0) for j in runs),
        seeks=len(seeks),
        flushes=sum(s["flush"] for s in seeks),
        worker_ms=round(sum(j.get("elapsed_ms", 0) for j in runs), 3),
    )
    return report
