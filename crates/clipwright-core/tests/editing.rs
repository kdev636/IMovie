use clipwright_core::{project::Project, EditError, Editor, Timeline};
use std::path::PathBuf;

fn editor_with_two_clips() -> Editor {
    let mut t = Timeline::new();
    t.append_source(PathBuf::from("a.mp4"), 10.0, true);
    t.append_source(PathBuf::from("b.mp4"), 4.0, false);
    Editor::new(t)
}

#[test]
fn locate_maps_timeline_time_to_source_time() {
    let e = editor_with_two_clips();
    assert_eq!(e.timeline().locate(0.0), Some((0, 0.0)));
    assert_eq!(e.timeline().locate(3.5), Some((0, 3.5)));
    assert_eq!(e.timeline().locate(10.5), Some((1, 0.5)));
    // Past the end clamps to the last clip's final frame.
    assert_eq!(e.timeline().locate(99.0), Some((1, 4.0)));
}

#[test]
fn split_creates_two_clips_and_undo_restores_one() {
    let mut e = editor_with_two_clips();
    let idx = e.split_at(4.0).unwrap();
    assert_eq!(idx, 1);
    let clips = &e.timeline().clips;
    assert_eq!(clips.len(), 3);
    assert_eq!(clips[0].src_out, 4.0);
    assert_eq!(clips[1].src_in, 4.0);
    assert_eq!(clips[1].src_out, 10.0);
    assert!((e.timeline().total_duration() - 14.0).abs() < 1e-9);

    e.undo().unwrap();
    assert_eq!(e.timeline().clips.len(), 2);
    e.redo().unwrap();
    assert_eq!(e.timeline().clips.len(), 3);
}

#[test]
fn split_rejects_slivers() {
    let mut e = editor_with_two_clips();
    assert_eq!(e.split_at(0.01), Err(EditError::TooShort));
    assert!(!e.can_undo(), "a failed edit must not record history");
}

#[test]
fn set_range_trims_and_validates() {
    let mut e = editor_with_two_clips();
    e.set_range(0, 2.0, 6.0).unwrap();
    assert!((e.timeline().clips[0].duration() - 4.0).abs() < 1e-9);
    assert_eq!(e.set_range(0, 5.0, 2.0), Err(EditError::OutOfRange));
    assert_eq!(e.set_range(9, 0.0, 1.0), Err(EditError::NoSuchClip(9)));
}

#[test]
fn delete_and_move_are_undoable() {
    let mut e = editor_with_two_clips();
    let removed = e.delete(0).unwrap();
    assert_eq!(removed.source, PathBuf::from("a.mp4"));
    assert_eq!(e.timeline().clips.len(), 1);
    e.undo().unwrap();

    e.move_clip(0, 1).unwrap();
    assert_eq!(e.timeline().clips[1].source, PathBuf::from("a.mp4"));
    e.undo().unwrap();
    assert_eq!(e.timeline().clips[0].source, PathBuf::from("a.mp4"));
}

#[test]
fn new_edit_clears_redo_history() {
    let mut e = editor_with_two_clips();
    e.delete(0).unwrap();
    e.undo().unwrap();
    assert!(e.can_redo());
    e.delete(1).unwrap();
    assert!(!e.can_redo());
    assert_eq!(e.redo(), Err(EditError::NothingToRedo));
}

#[test]
fn project_round_trips_through_json_file() {
    let mut project = Project::new("Holiday");
    project
        .timeline
        .append_source(PathBuf::from("/videos/with space.mp4"), 7.25, true);
    let dir = std::env::temp_dir().join(format!("clipwright-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("holiday.clipwright.json");
    project.save(&path).unwrap();
    let loaded = Project::load(&path).unwrap();
    assert_eq!(loaded, project);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn export_plan_trims_scales_and_substitutes_silence() {
    let mut project = Project::new("x");
    project
        .timeline
        .append_source(PathBuf::from("cam one.mov"), 10.0, true);
    project
        .timeline
        .append_source(PathBuf::from("b.mp4"), 4.0, false);
    project.timeline.clips[0].src_in = 1.5;
    let args = plan_export_for_test(&project);
    let joined: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let graph = joined
        .iter()
        .find(|a| a.contains("concat=n=2"))
        .expect("filter graph");
    assert!(graph.contains("[0:v]trim=start=1.500000:end=10.000000"));
    assert!(
        graph.contains("anullsrc=r=48000:cl=stereo"),
        "clip without audio gets silence"
    );
    assert!(graph.contains("[v0][a0][v1][a1]concat=n=2:v=1:a=1[outv][outa]"));
    // Paths stay as separate arguments, never inside a shell string.
    assert!(joined
        .windows(2)
        .any(|w| w[0] == "-i" && w[1] == "cam one.mov"));
    assert_eq!(joined.last().unwrap(), "out.mp4");
}

#[test]
fn export_requires_clips() {
    let project = Project::new("empty");
    assert!(clipwright_core::plan_export(&project, PathBuf::from("out.mp4")).is_err());
}

fn plan_export_for_test(project: &Project) -> Vec<std::ffi::OsString> {
    clipwright_core::plan_export(project, PathBuf::from("out.mp4")).unwrap()
}

#[test]
fn untracked_drag_commits_as_one_undo_step() {
    let mut e = editor_with_two_clips();
    let before = e.timeline().clone();
    for step in 0..20 {
        e.edit_untracked(|t| t.clips[0].src_out = 9.0 - step as f64 * 0.1);
    }
    assert!(!e.can_undo(), "live drag frames must not create history");
    e.commit_history(before.clone());
    assert!(e.can_undo());
    e.undo().unwrap();
    assert_eq!(e.timeline(), &before);
}
