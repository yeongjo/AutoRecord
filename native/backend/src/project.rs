use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Write,
    path::Path,
};

pub fn number(value: &Value) -> Result<f64> {
    value
        .as_f64()
        .filter(|n| n.is_finite())
        .context("유효한 숫자가 필요합니다.")
}
pub fn text(value: &Value) -> Result<&str> {
    value.as_str().context("문자열이 필요합니다.")
}
pub fn duration(project: &Value) -> Result<f64> {
    let value = number(&project["duration"])?;
    ensure!(value > 0.0, "영상 길이가 올바르지 않습니다.");
    Ok(value)
}
pub fn validate_clips(clips: &Value, duration: f64) -> Result<()> {
    let clips = clips.as_array().context("Invalid clips")?;
    ensure!(clips.len() <= 10000, "Too many clips");
    let mut previous = 0.0;
    for clip in clips {
        let start = number(&clip["start"])?;
        let end = number(&clip["end"])?;
        ensure!(
            start >= previous
                && start >= 0.0
                && start < end
                && end <= duration
                && clip["selected"].is_boolean(),
            "Clips must be ordered, non-overlapping and inside the recording"
        );
        previous = end;
    }
    Ok(())
}
pub fn save(path: &Path, project: &Value) -> Result<()> {
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Project directory missing")?)?;
    serde_json::to_writer_pretty(file.as_file_mut(), project)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
pub fn load(path: &Path) -> Result<Value> {
    let project: Value = serde_json::from_slice(&fs::read(path)?)?;
    validate_clips(&project["clips"], duration(&project)?)?;
    Ok(project)
}
pub fn without_samples(project: &Value) -> Value {
    Value::Object(
        project
            .as_object()
            .unwrap()
            .iter()
            .filter(|(key, _)| key.as_str() != "samples")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}
fn settings(detection: &Value) -> Result<(f64, usize, f64)> {
    let threshold = number(&detection["threshold"])?;
    let hits = detection["hits"].as_u64().context("Invalid hit count")?;
    let cooldown = number(&detection["cooldown"])?;
    ensure!(
        threshold > 0.0 && threshold <= 1.0 && (1..=1000).contains(&hits) && cooldown >= 0.0,
        "Invalid detection settings"
    );
    let required = if detection["hits_are_samples"] == true { hits as usize } else { hits as usize * 2 - 1 };
    Ok((threshold, required, cooldown))
}
fn sorted_samples(samples: &Value) -> Result<Vec<Value>> {
    let mut rows = samples
        .as_array()
        .context("저장된 분석 점수가 없습니다.")?
        .clone();
    for row in &rows {
        let score = number(&row["laughter_score"])?;
        ensure!(
            number(&row["seconds"])? >= 0.0 && (0.0..=1.0).contains(&score),
            "Invalid saved score"
        );
        text(&row["source"])?;
    }
    rows.sort_by(|a, b| {
        a["seconds"]
            .as_f64()
            .unwrap()
            .total_cmp(&b["seconds"].as_f64().unwrap())
    });
    Ok(rows)
}
pub fn select(samples: &Value, detection: &Value) -> Result<(Vec<Value>, Vec<Value>)> {
    let (threshold, required, cooldown) = settings(detection)?;
    let mut tracks: HashMap<String, (f64, usize, f64, Vec<Value>, bool)> = HashMap::new();
    let mut marks = Vec::new();
    let mut windows = Vec::new();
    let mut last_mark = f64::NEG_INFINITY;
    for row in sorted_samples(samples)? {
        let at = number(&row["seconds"])?;
        let track = tracks.entry(text(&row["source"])?.to_owned()).or_insert((
            f64::NEG_INFINITY,
            0,
            f64::NEG_INFINITY,
            Vec::new(),
            false,
        ));
        let qualifies = number(&row["laughter_score"])? >= threshold;
        let interval = row["check_rate"].as_u64().filter(|rate| (1..=24).contains(rate)).map(|rate| 1.5 / rate as f64).unwrap_or(0.75);
        if at - track.0 > interval {
            track.1 = 0;
            track.3.clear();
            track.4 = false;
        }
        track.0 = at;
        if !qualifies {
            track.1 = 0;
            track.3.clear();
            track.4 = false;
            continue;
        }
        track.1 += 1;
        if track.1 >= required && at - track.2 >= cooldown {
            track.2 = at;
            track.1 = 0;
            if at - last_mark >= cooldown {
                marks.push(row.clone());
                last_mark = at;
            }
        }
        if track.4 {
            windows.push(row);
        } else {
            track.3.push(row);
            if track.3.len() >= required {
                windows.append(&mut track.3);
                track.4 = true;
            }
        }
    }
    windows.sort_by(|a, b| {
        a["seconds"]
            .as_f64()
            .unwrap()
            .total_cmp(&b["seconds"].as_f64().unwrap())
    });
    Ok((marks, windows))
}
pub fn make_clips(marks: &[Value], duration: f64, before: f64, after: f64) -> Result<Value> {
    ensure!(
        before.is_finite()
            && after.is_finite()
            && (0.0..=60.0).contains(&before)
            && (0.0..=60.0).contains(&after),
        "앞뒤 여유 시간은 각각 0~60초여야 합니다."
    );
    let mut intervals = Vec::new();
    for mark in marks {
        let at = number(&mark["seconds"])?;
        let start = (at - before).max(0.0);
        let end = (at + after + if mark["source"] == "manual" { 0.0 } else { 1.0 }).min(duration);
        if end > start {
            intervals.push((start, end, mark.clone()));
        }
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<Value> = Vec::new();
    for (start, end, mark) in intervals {
        if let Some(last) = merged
            .last_mut()
            .filter(|last| start <= last["end"].as_f64().unwrap())
        {
            last["end"] = json!(end.max(last["end"].as_f64().unwrap()));
            last["bookmarks"].as_array_mut().unwrap().push(mark);
        } else {
            merged.push(json!({"start":start,"end":end,"selected":true,"bookmarks":[mark]}));
        }
    }
    let mut timeline = Vec::new();
    let mut cursor = 0.0;
    for mut clip in merged {
        let start = number(&clip["start"])?;
        if cursor < start {
            timeline.push(json!({"start":cursor,"end":start,"selected":false,"bookmarks":[],"suitability_score":0}));
        }
        let score = clip["bookmarks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["laughter_score"].as_f64())
            .max_by(f64::total_cmp);
        clip["suitability_score"] = score
            .map(|s| json!((s * 1000.0).round() / 10.0))
            .unwrap_or(Value::Null);
        cursor = number(&clip["end"])?;
        timeline.push(clip);
    }
    if cursor < duration {
        timeline.push(json!({"start":cursor,"end":duration,"selected":false,"bookmarks":[],"suitability_score":0}));
    }
    Ok(json!(timeline))
}
pub fn reselect(project: &Value, data: &Value) -> Result<Value> {
    let mut result = project.clone();
    result["detection"]["threshold"] = data["threshold"].clone();
    let before = data
        .get("before")
        .or_else(|| project["padding"].get("before"))
        .map(number)
        .transpose()?
        .unwrap_or(8.0);
    let after = data
        .get("after")
        .or_else(|| project["padding"].get("after"))
        .map(number)
        .transpose()?
        .unwrap_or(3.0);
    let (mut marks, mut windows) = select(&project["samples"], &result["detection"])?;
    let manual: Vec<Value> = project["bookmarks"]
        .as_array()
        .context("Invalid bookmarks")?
        .iter()
        .filter(|m| m["source"] == "manual")
        .cloned()
        .collect();
    marks.extend(manual.clone());
    windows.extend(manual);
    result["bookmarks"] = json!(marks);
    result["padding"] = json!({"before":before,"after":after});
    result["clips"] = make_clips(&windows, duration(project)?, before, after)?;
    Ok(result)
}
pub fn bookmark(project: &Value, data: &Value) -> Result<Value> {
    let duration = duration(project)?;
    let at = number(&data["seconds"])?;
    ensure!(at >= 0.0 && at <= duration, "Invalid bookmark time");
    validate_clips(&data["clips"], duration)?;
    let mark = json!({"seconds":at,"source":"manual","laughter_score":null});
    let window = make_clips(
        &[mark.clone()],
        duration,
        number(&data["before"])?,
        number(&data["after"])?,
    )?;
    let mut window = window
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["selected"] == true)
        .cloned()
        .context("Bookmark padding must include a non-empty interval")?;
    let start = number(&window["start"])?;
    let end = number(&window["end"])?;
    let mut clips = Vec::new();
    let mut marks = Vec::new();
    for clip in data["clips"].as_array().unwrap() {
        let a = number(&clip["start"])?;
        let b = number(&clip["end"])?;
        if a < start {
            let mut part = clip.clone();
            part["end"] = json!(b.min(start));
            clips.push(part);
        }
        if b > end {
            let mut part = clip.clone();
            part["start"] = json!(a.max(end));
            clips.push(part);
        }
        if a < end && b > start {
            if let Some(bookmarks) = clip["bookmarks"].as_array() {
                marks.extend(
                    bookmarks
                        .iter()
                        .filter(|m| {
                            m["seconds"]
                                .as_f64()
                                .is_some_and(|at| at >= start && at <= end)
                        })
                        .cloned(),
                );
            }
        }
    }
    marks.push(mark.clone());
    window["bookmarks"] = json!(marks);
    clips.push(window);
    clips.sort_by(|a, b| {
        a["start"]
            .as_f64()
            .unwrap()
            .total_cmp(&b["start"].as_f64().unwrap())
    });
    let mut result = project.clone();
    result["clips"] = json!(clips);
    validate_clips(&result["clips"], duration)?;
    result["bookmarks"]
        .as_array_mut()
        .context("Invalid bookmarks")?
        .push(mark);
    Ok(result)
}
pub fn graph(project: &Value) -> Result<Value> {
    let duration = duration(project)?;
    if project.get("samples").is_none() {
        return Ok(json!({"available":false,"step":duration/2000.0,"series":[]}));
    }
    let rows = sorted_samples(&project["samples"])?;
    let mut sources: BTreeMap<String, BTreeMap<usize, Value>> = BTreeMap::new();
    for row in &rows {
        sources.entry(text(&row["source"])?.to_owned()).or_default();
    }
    ensure!(sources.len() <= 64, "Too many audio sources");
    let bins = 2000usize.min(8000 / sources.len().max(1));
    let step = duration / bins as f64;
    for row in rows {
        let at = number(&row["seconds"])?;
        ensure!(at <= duration, "Score outside recording");
        let values = sources.get_mut(text(&row["source"])?).unwrap();
        let bucket = ((at / step) as usize).min(bins - 1);
        if values
            .get(&bucket)
            .is_none_or(|old| old[1].as_f64().unwrap() < row["laughter_score"].as_f64().unwrap())
        {
            values.insert(bucket, json!([at, row["laughter_score"]]));
        }
    }
    Ok(
        json!({"available":true,"step":step,"series":sources.into_iter().map(|(source,points)| json!({"source":source,"points":points.into_values().collect::<Vec<_>>()})).collect::<Vec<_>>()}),
    )
}
/// A project is one timeline of consecutive source ranges ("parts"). Clips, bookmarks and samples
/// use timeline seconds, so editing works the same however many recordings are joined.
///
/// `part_id` marks which added recording a part came from: the two halves of a part that another
/// recording was dropped into share it, and the same recording added twice gets two.
pub fn parts(project: &Value) -> Vec<Value> {
    if let Some(parts) = project["parts"].as_array() {
        let mut parts = parts.clone();
        // Timelines joined before 0.1.7 have no ids: a part that resumes where an earlier one
        // of the same file stopped belongs to it.
        for index in 0..parts.len() {
            if parts[index]["part_id"].is_string() { continue; }
            let head = parts[..index].iter().rev().find(|head| head["video"] == parts[index]["video"] && head["out"] == parts[index]["in"]);
            parts[index]["part_id"] = head.map_or_else(|| json!(format!("part-{index}")), |head| head["part_id"].clone());
            parts[index]["title"] = json!(stem(&parts[index]["video"]));
        }
        return parts;
    }
    let mut names: Vec<String> = Vec::new();
    let audio: Vec<Value> = project["audio_tracks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|track| {
            // Tracks are matched by name across recordings, so names must be unique within one.
            let base = track["name"].as_str().unwrap_or("오디오").to_owned();
            let mut name = base.clone();
            let mut copy = 2;
            while names.contains(&name) {
                name = format!("{base} {copy}");
                copy += 1;
            }
            names.push(name.clone());
            json!({"index":track["index"],"name":name})
        })
        .collect();
    let title = project["title"].as_str().map_or_else(|| stem(&project["video"]), str::to_owned);
    vec![json!({"part_id":"base","title":title,"video":project["video"],"in":0.0,"out":project["duration"],"audio_only":project["audio_only"] == true,"audio":audio})]
}
fn stem(video: &Value) -> String {
    Path::new(video.as_str().unwrap_or_default()).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
/// Source ranges covering a timeline interval: (part, seconds inside that source, length).
pub fn pieces(parts: &[Value], start: f64, end: f64) -> Result<Vec<(usize, f64, f64)>> {
    let mut offset = 0.0;
    let mut result = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let from = number(&part["in"])?;
        let length = number(&part["out"])? - from;
        let low = start.max(offset);
        let high = end.min(offset + length);
        if high - low > 0.001 {
            result.push((index, from + low - offset, high - low));
        }
        offset += length;
    }
    Ok(result)
}
/// Moves everything at or after `at` later by `by` seconds.
fn shift(rows: &Value, at: f64, by: f64) -> Vec<Value> {
    let mut rows = rows.as_array().cloned().unwrap_or_default();
    for row in &mut rows {
        if let Some(seconds) = row["seconds"].as_f64().filter(|s| *s >= at) {
            row["seconds"] = json!(seconds + by);
        }
    }
    rows
}
/// A copy of `project` with the whole `other` recording placed at timeline second `at`.
/// Neither source file changes; `other` is only read.
pub fn insert(project: &Value, other: &Value, at: f64) -> Result<Value> {
    let base = duration(project)?;
    let added = duration(other)?;
    ensure!(at.is_finite() && (0.0..=base).contains(&at), "타임라인 밖에는 넣을 수 없습니다.");
    validate_clips(&other["clips"], added)?;

    let existing = parts(project);
    let mut tracks = project["audio_tracks"].as_array().cloned().unwrap_or_default();
    // A first join takes over the unique names the part carries.
    if project["parts"].is_null() {
        for (track, unique) in tracks.iter_mut().zip(existing[0]["audio"].as_array().into_iter().flatten()) {
            track["name"] = unique["name"].clone();
        }
    }
    for part in parts(other) {
        for audio in part["audio"].as_array().into_iter().flatten() {
            if !tracks.iter().any(|track| track["name"] == audio["name"]) {
                tracks.push(json!({"name":audio["name"],"enabled":true}));
            }
        }
    }
    for (index, track) in tracks.iter_mut().enumerate() {
        track["index"] = json!(index);
    }

    let mut joined = Vec::new();
    // Everything this call adds is one removable block under a new id.
    let id = json!(uuid::Uuid::new_v4().simple().to_string());
    let title = other["title"].as_str().map_or_else(|| stem(&other["video"]), str::to_owned);
    let mut added_parts = parts(other);
    for part in &mut added_parts {
        part["part_id"] = id.clone();
        part["title"] = json!(title);
    }
    let mut incoming = Some(added_parts);
    let mut offset = 0.0;
    for part in existing {
        let from = number(&part["in"])?;
        let length = number(&part["out"])? - from;
        let cut = at - offset;
        offset += length;
        if incoming.is_none() || cut >= length - 0.001 {
            joined.push(part);
        } else if cut > 0.001 {
            let mut head = part.clone();
            head["out"] = json!(from + cut);
            let mut tail = part.clone();
            tail["in"] = json!(from + cut);
            joined.push(head);
            joined.extend(incoming.take().unwrap());
            joined.push(tail);
        } else {
            joined.extend(incoming.take().unwrap());
            joined.push(part);
        }
    }
    joined.extend(incoming.into_iter().flatten());

    let mut inserted = other["clips"].as_array().unwrap().clone();
    if !inserted.iter().any(|clip| clip["selected"] == true) {
        inserted = vec![json!({"start":0.0,"end":added,"selected":true,"bookmarks":[]})];
    }
    for clip in &mut inserted {
        clip["start"] = json!(number(&clip["start"])? + at);
        clip["end"] = json!(number(&clip["end"])? + at);
        if clip["bookmarks"].is_array() {
            clip["bookmarks"] = json!(shift(&clip["bookmarks"], 0.0, at));
        }
    }
    let mut before = Vec::new();
    let mut after = Vec::new();
    for clip in project["clips"].as_array().context("Invalid clips")? {
        let start = number(&clip["start"])?;
        let end = number(&clip["end"])?;
        let marks = |keep: &dyn Fn(f64) -> bool| -> Vec<Value> {
            clip["bookmarks"].as_array().into_iter().flatten()
                .filter(|m| m["seconds"].as_f64().is_some_and(keep))
                .cloned()
                .collect()
        };
        let crosses = start < at && end > at;
        if start < at {
            let mut head = clip.clone();
            head["end"] = json!(end.min(at));
            if crosses && clip["bookmarks"].is_array() {
                head["bookmarks"] = json!(marks(&|s| s < at));
            }
            before.push(head);
        }
        if end > at {
            let mut tail = clip.clone();
            tail["start"] = json!(start.max(at) + added);
            tail["end"] = json!(end + added);
            if clip["bookmarks"].is_array() {
                let kept = if crosses { json!(marks(&|s| s >= at)) } else { clip["bookmarks"].clone() };
                tail["bookmarks"] = json!(shift(&kept, 0.0, added));
            }
            after.push(tail);
        }
    }

    let mut result = project.clone();
    result.as_object_mut().context("Invalid project")?.remove("title");
    before.extend(inserted);
    before.extend(after);
    result["clips"] = json!(before);
    result["duration"] = json!(base + added);
    result["audio_only"] = json!(joined.iter().all(|part| part["audio_only"] == true));
    result["parts"] = json!(joined);
    result["audio_tracks"] = json!(tracks);
    let mut marks = shift(&project["bookmarks"], at, added);
    marks.extend(shift(&other["bookmarks"], 0.0, at));
    result["bookmarks"] = json!(marks);
    if project["samples"].is_array() || other["samples"].is_array() {
        let mut samples = shift(&project["samples"], at, added);
        samples.extend(shift(&other["samples"], 0.0, at));
        result["sample_count"] = json!(samples.len());
        result["samples"] = json!(samples);
    }
    validate_clips(&result["clips"], base + added)?;
    Ok(result)
}
/// A copy of a joined `project` holding only the parts of `part_id` (`matching`) or all the
/// others, rippled together. Source files are not touched.
pub fn filter(project: &Value, part_id: &str, matching: bool) -> Result<Value> {
    let total = duration(project)?;
    validate_clips(&project["clips"], total)?;
    let mut kept: Vec<Value> = Vec::new();
    // Stretches of the old timeline that stay: (old start, old end, new start).
    let mut spans: Vec<(f64, f64, f64)> = Vec::new();
    let (mut old, mut new, mut dropped) = (0.0, 0.0, false);
    for part in parts(project) {
        let length = number(&part["out"])? - number(&part["in"])?;
        if (part["part_id"] == part_id) == matching {
            match spans.last_mut() {
                Some(span) if span.1 == old => span.1 = old + length,
                _ => spans.push((old, old + length, new)),
            }
            // The halves around a removed recording become one part again.
            match kept.last_mut() {
                Some(last) if last["part_id"] == part["part_id"] && last["video"] == part["video"] && last["out"] == part["in"] => last["out"] = part["out"].clone(),
                _ => kept.push(part),
            }
            new += length;
        } else {
            dropped = true;
        }
        old += length;
    }
    ensure!(!kept.is_empty() && dropped, "타임라인에서 뺄 수 없는 녹화입니다.");

    let remap = |rows: &Value| -> Vec<Value> {
        rows.as_array().into_iter().flatten().filter_map(|row| {
            let at = row["seconds"].as_f64()?;
            let (start, _, to) = spans.iter().find(|(start, end, _)| at >= *start && (at < *end || (*end >= total && at <= *end)))?;
            let mut row = row.clone();
            row["seconds"] = json!(at - start + to);
            Some(row)
        }).collect()
    };
    let mut clips = Vec::new();
    for clip in project["clips"].as_array().context("Invalid clips")? {
        let (start, end) = (number(&clip["start"])?, number(&clip["end"])?);
        for &(from, until, to) in &spans {
            let (low, high) = (start.max(from), end.min(until));
            if high - low <= 0.001 { continue; }
            let mut piece = clip.clone();
            piece["start"] = json!(low - from + to);
            piece["end"] = json!((high - from + to).min(new));
            if clip["bookmarks"].is_array() {
                piece["bookmarks"] = json!(clip["bookmarks"].as_array().into_iter().flatten()
                    .filter_map(|mark| {
                        let at = mark["seconds"].as_f64().filter(|at| *at >= low && (*at < high || (high == end && *at <= high)))?;
                        let mut mark = mark.clone();
                        mark["seconds"] = json!(at - from + to);
                        Some(mark)
                    })
                    .collect::<Vec<_>>());
            }
            clips.push(piece);
        }
    }

    let mut result = project.clone();
    result["clips"] = json!(clips);
    result["duration"] = json!(new);
    result["audio_only"] = json!(kept.iter().all(|part| part["audio_only"] == true));
    if project["bookmarks"].is_array() { result["bookmarks"] = json!(remap(&project["bookmarks"])); }
    if project["samples"].is_array() {
        let samples = remap(&project["samples"]);
        result["sample_count"] = json!(samples.len());
        result["samples"] = json!(samples);
    }
    let named = |name: &Value| kept.iter().any(|part| part["audio"].as_array().is_some_and(|rows| rows.iter().any(|row| row["name"] == *name)));
    let mut tracks: Vec<Value> = project["audio_tracks"].as_array().into_iter().flatten().filter(|track| named(&track["name"])).cloned().collect();
    for (index, track) in tracks.iter_mut().enumerate() { track["index"] = json!(index); }

    if !kept.iter().any(|part| part["video"] == project["video"]) { result["video"] = kept[0]["video"].clone(); }
    // One whole recording is an ordinary project again, with its own audio stream numbers.
    if kept.len() == 1 && number(&kept[0]["in"])? == 0.0 {
        let part = &kept[0];
        result["video"] = part["video"].clone();
        result["audio_tracks"] = json!(part["audio"].as_array().into_iter().flatten().map(|audio| {
            let enabled = tracks.iter().find(|track| track["name"] == audio["name"]).is_none_or(|track| track["enabled"] != false);
            json!({"index":audio["index"],"name":audio["name"],"enabled":enabled})
        }).collect::<Vec<_>>());
        result.as_object_mut().context("Invalid project")?.remove("parts");
    } else {
        result["audio_tracks"] = json!(tracks);
        result["parts"] = json!(kept);
    }
    validate_clips(&result["clips"], new)?;
    Ok(result)
}
pub fn valid_video(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| {
                ["mp4", "mkv", "webm", "mov", "flv", "ts", "avi", "m4v", "m4a", "mp3", "wav", "flac", "ogg"]
                    .contains(&ext.to_lowercase().as_str())
            })
}
pub fn checked_name(name: &str) -> Result<()> {
    if name.is_empty() || name.contains(['/', '\\', ':']) || !name.ends_with(".json") {
        bail!("Invalid project name");
    }
    Ok(())
}
