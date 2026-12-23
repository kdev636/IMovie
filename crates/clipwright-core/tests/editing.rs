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
    assert!(
        graph.contains("[rv0][rv1]concat=n=2:v=1:a=0[mainv]")
            && graph.contains("[ra0][ra1]concat=n=2:v=0:a=1[maina]")
    );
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

use clipwright_core::effects::{Effect, Keyframe, Param, Transition};
use clipwright_core::timeline::ClipKind;

#[test]
fn keyframes_interpolate_and_hold_at_the_ends() {
    let mut p = Param::constant(0.0);
    p.set_key(1.0, 0.0);
    p.set_key(3.0, 1.0);
    assert_eq!(p.at(0.0), 0.0);
    assert!((p.at(2.0) - 0.5).abs() < 1e-9);
    assert_eq!(p.at(10.0), 1.0);
    // Stored order does not matter.
    p.keys.reverse();
    assert!((p.at(2.0) - 0.5).abs() < 1e-9);
    assert!(p.ffmpeg_expr("t").contains("lt(t,"));
}

#[test]
fn effects_are_registered_and_clamped() {
    let mut e = editor_with_two_clips();
    let idx = e.add_effect(0, "color").unwrap();
    e.set_param(0, idx, "contrast", 99.0).unwrap();
    assert_eq!(e.timeline().clips[0].effects[idx].value("contrast"), 2.0);
    assert_eq!(
        e.add_effect(0, "nope"),
        Err(EditError::UnknownEffect("nope".into()))
    );
    e.toggle_effect(0, idx).unwrap();
    assert!(!e.timeline().clips[0].effects[idx].enabled);
}

#[test]
fn transition_shortens_the_timeline_by_its_overlap() {
    let mut e = editor_with_two_clips();
    assert_eq!(
        e.set_transition(
            0,
            Some(Transition {
                kind: "fade".into(),
                duration: 0.5
            })
        ),
        Err(EditError::BadTransitionTarget)
    );
    assert!(e.set_transition(0, None).is_ok());
    e.set_transition(
        1,
        Some(Transition {
            kind: "fade".into(),
            duration: 1.0,
        }),
    )
    .unwrap();
    assert!((e.timeline().total_duration() - 13.0).abs() < 1e-9);
    assert!((e.timeline().start_of(1) - 9.0).abs() < 1e-9);
    assert_eq!(
        e.set_transition(
            1,
            Some(Transition {
                kind: "fade".into(),
                duration: 9.0
            })
        ),
        Err(EditError::TransitionTooLong)
    );
    assert_eq!(
        e.set_transition(
            1,
            Some(Transition {
                kind: "spin".into(),
                duration: 0.5
            })
        ),
        Err(EditError::UnknownTransition("spin".into()))
    );
}

#[test]
fn overlay_tracks_place_clips_at_explicit_times() {
    let mut e = editor_with_two_clips();
    let idx = e.add_overlay(1, 2.5, PathBuf::from("logo.png"), 3.0, false);
    assert_eq!(e.timeline().clips[idx].track, 1);
    assert_eq!(e.timeline().start_of(idx), 2.5);
    // Overlays do not change main-track timing, but can extend the timeline.
    assert!((e.timeline().total_duration() - 14.0).abs() < 1e-9);
    e.add_title("Hello: 100%", 2.0);
    assert!(matches!(e.timeline().clips[3].kind, ClipKind::Title { .. }));
}

#[test]
fn project_v1_files_load_with_defaults() {
    let v1 = r#"{"format_version":1,"name":"Old","width":1280,"height":720,"fps":30,
        "timeline":{"clips":[{"id":1,"source":"a.mp4","src_in":0.0,"src_out":5.0,"has_audio":true}],"next_id":2}}"#;
    let dir = std::env::temp_dir().join(format!("clipwright-v1-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.clipwright.json");
    std::fs::write(&path, v1).unwrap();
    let project = Project::load(&path).unwrap();
    let clip = &project.timeline.clips[0];
    assert_eq!(clip.track, 0);
    assert!(clip.effects.is_empty());
    assert!(clip.transition_in.is_none());
    project.save(&path).unwrap();
    assert_eq!(Project::load(&path).unwrap().format_version, 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn undo_history_is_capped() {
    let mut e = editor_with_two_clips();
    for _ in 0..(clipwright_core::edit::UNDO_LIMIT + 50) {
        e.set_fades(0, 0.1, 0.1).unwrap();
    }
    let mut undone = 0;
    while e.undo().is_ok() {
        undone += 1;
    }
    assert_eq!(undone, clipwright_core::edit::UNDO_LIMIT);
}

#[test]
fn keyframe_struct_is_serialisable() {
    let k = Keyframe { t: 1.0, v: 2.0 };
    let json = serde_json::to_string(&k).unwrap();
    let back: Keyframe = serde_json::from_str(&json).unwrap();
    assert_eq!(back, k);
    let _ = Effect::new("blur").unwrap();
}
