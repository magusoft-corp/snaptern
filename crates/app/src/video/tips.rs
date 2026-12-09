//! Tooltips of the video editor's toolbar, transport and timeline controls. Markup tools
//! reuse the image editor's looping previews of the same tools.

use crate::editor::tips::shortcut;
use crate::tooltip::TipContent;

/// Tooltip for a control key reported by `tip-hover` in video.slint.
pub fn content(key: &str) -> Option<TipContent> {
    if let Some(i) = key.strip_prefix("tool:") {
        // (title, shortcut, description, the image editor's index of the same tool)
        let (title, keys, description, editor_tool) = match i.parse::<i32>().ok()? {
            0 => (
                "Select",
                "V",
                "Select markups on the video to move or resize them. Drag a markup's ends in the timeline to set when it shows.",
                0,
            ),
            1 => (
                "Arrow",
                "A",
                "Point at something with an arrow while it's on screen.",
                1,
            ),
            2 => ("Rectangle", "R", "Outline an area with a rectangle.", 3),
            3 => (
                "Text",
                "T",
                "Click the video to type a label, then press Return.",
                7,
            ),
            4 => (
                "Highlight",
                "H",
                "Mark an area with a translucent marker.",
                6,
            ),
            5 => (
                "Blur",
                "B",
                "Drag over private details to blur them in the exported video.",
                9,
            ),
            6 => (
                "Step",
                "N",
                "Click to drop numbered steps (1, 2, 3…) for walkthroughs.",
                8,
            ),
            _ => return None,
        };
        return Some(TipContent {
            title: title.into(),
            shortcut: keys.into(),
            description: description.into(),
            preview: crate::editor::tip_preview(&format!("tool:{editor_tool}")),
        });
    }
    let (title, keys, description) = match key {
        "undo" => ("Undo", "cmd+z", "Take back the last change."),
        "redo" => (
            "Redo",
            "cmd+shift+z",
            "Bring back the change you just undid.",
        ),
        "export" => (
            "Export",
            "cmd+e",
            "Save the edited video as MP4, WebM or GIF, with the markups burned in.",
        ),
        "start" => (
            "Go to Start",
            "Home",
            "Jump to the start of the trimmed video.",
        ),
        "prev-frame" => (
            "Previous Frame",
            "←",
            "Step back one frame. Hold Shift to step back one second.",
        ),
        "play" => (
            "Play / Pause",
            "Space",
            "J, K, L play backwards, pause and play faster.",
        ),
        "next-frame" => (
            "Next Frame",
            "→",
            "Step forward one frame. Hold Shift to step forward one second.",
        ),
        "end" => ("Go to End", "End", "Jump to the end of the trimmed video."),
        "mark-in" => (
            "Mark In",
            "I",
            "Start a selection at the playhead, then Mark Out and Cut to remove that part.",
        ),
        "mark-out" => ("Mark Out", "O", "End the selection at the playhead."),
        "cut" => (
            "Cut",
            "X",
            "Remove the part between Mark In and Mark Out. You can restore it from the timeline.",
        ),
        "mute" => (
            "Turn Sound Off",
            "M",
            "Only the preview: export has its own Mute option.",
        ),
        "unmute" => (
            "Turn Sound On",
            "M",
            "Only the preview: export has its own Mute option.",
        ),
        "rate" => (
            "Playback Speed",
            "",
            "Click to cycle through 1×, 1.5×, 2× and 0.5× for watching here. To speed up part of the video in the export, click the speed lane under the zooms.",
        ),
        "clicks" => (
            "Show Clicks",
            "",
            "Draws a ripple wherever the mouse was clicked while recording.",
        ),
        "grid" => (
            "Show Grid",
            "cmd+'",
            "Shows a grid over the video and snaps markups to it. Markups always line up with the centre and with each other; hold Option (Alt) to place them freely.",
        ),
        "shortcuts" => (
            "Keyboard Shortcuts",
            "?",
            "Show every key the video editor understands.",
        ),
        "inspector" => (
            "Style",
            "",
            "Show or hide the backdrop, zoom, cursor and overlay settings.",
        ),
        "speed-section" => (
            "Speed Section",
            "",
            "Plays this part faster or slower, in the export too. Double-click to change the speed, right-click to turn it off, drag the ends to resize, Delete removes it.",
        ),
        "zoom-section" => (
            "Zoom",
            "",
            "Double-click or press Return for its settings, right-click to turn it off. Drag to move, drag the ends to resize, Delete removes it.",
        ),
        "caption-section" => (
            "Caption",
            "",
            "Speech captions are grey, step notes blue. Click to edit it in the Overlays tab, drag to move, drag the ends to resize, Delete removes it.",
        ),
        "music-section" => (
            "Music",
            "",
            "Plays under the whole video unless you trim it. Click for its volume, fades and licence, drag to move, drag the ends to trim, Delete removes it.",
        ),
        "auto-zoom" => (
            "Add Zooms from Clicks",
            "",
            "Creates a zoom around each burst of clicks in the recording.",
        ),
        "restore" => return Some(TipContent::label("Restore removed part")),
        _ => return None,
    };
    let keys = if keys.contains('+') {
        shortcut(keys)
    } else {
        keys.to_string()
    };
    Some(TipContent {
        title: title.into(),
        shortcut: keys.into(),
        description: description.into(),
        preview: None,
    })
}

#[cfg(test)]
mod tests {
    use super::content;

    #[test]
    fn every_control_has_a_tip() {
        for i in 0..7 {
            let tip = content(&format!("tool:{i}")).expect("tool tip");
            assert!(!tip.title.is_empty() && !tip.description.is_empty());
            assert!(tip.preview.is_some(), "tool {i} has a preview");
        }
        for key in [
            "undo",
            "redo",
            "export",
            "start",
            "prev-frame",
            "play",
            "next-frame",
            "end",
            "mark-in",
            "mark-out",
            "cut",
            "mute",
            "unmute",
            "rate",
            "clicks",
            "grid",
            "shortcuts",
            "inspector",
            "auto-zoom",
            "speed-section",
            "zoom-section",
            "caption-section",
            "music-section",
            "restore",
        ] {
            assert!(content(key).is_some(), "{key}");
        }
        assert!(content("tool:7").is_none());
        assert!(content("nope").is_none());
    }
}
