//! The test scenarios: what runs on this computer, what the tester does on the phone and
//! what they are asked afterwards.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Only the monitors run.
    Observe,
    /// Phone → computer.
    Receive,
    /// Computer → phone.
    Send,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    None,
    /// Snaptern's own Quick Share implementation (`crates/share`).
    Snaptern,
    /// rquickshare's `rqs_lib`, as an independent reference.
    Rquickshare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Announce {
    None,
    /// What the app ships: mdns-sd on every non-virtual interface, IPv4 and IPv6.
    Builtin,
    /// mdns-sd bound to the Wi-Fi interface, IPv4 only, re-announced when a phone's
    /// Bluetooth "I want to share" beacon is seen.
    WifiOnly,
    /// The system's Avahi daemon over D-Bus, Wi-Fi interface, IPv4.
    Avahi,
    /// The engine announces itself (rquickshare).
    Engine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Wake {
    None,
    /// The app's Bluetooth wake-up (BlueZ broadcast, random tail).
    Snaptern,
    /// rquickshare's exact bytes, connectable "peripheral" type, service UUID listed,
    /// 100 ms interval.
    Aggressive,
    /// The engine wakes devices itself (rquickshare).
    Engine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Payload {
    None,
    /// A ~300 KB PNG.
    Small,
    /// A 150 MB file.
    Large,
}

#[derive(Debug, Clone, Serialize)]
pub struct Question {
    pub id: &'static str,
    pub text: &'static str,
    /// Empty: free text.
    pub options: &'static [&'static str],
}

#[derive(Debug, Clone, Serialize)]
pub struct Scenario {
    pub id: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    /// What the scenario finds out.
    pub goal: &'static str,
    pub direction: Direction,
    pub engine: Engine,
    pub announce: Announce,
    pub wake: Wake,
    pub payload: Payload,
    /// Seconds the lab waits before accepting an incoming request.
    pub accept_delay: u64,
    /// How the computer and phone must be set up before starting.
    pub setup: &'static [&'static str],
    /// What the tester does after pressing Start.
    pub steps: &'static [&'static str],
    pub questions: &'static [Question],
}

const SEEN_OPTIONS: &[&str] = &[
    "Yes, under 3 s",
    "Yes, 3-10 s",
    "Yes, 10-30 s",
    "Yes, after more than 30 s",
    "Only after closing and reopening the share sheet",
    "Never",
];

const PHONE_RESULT_RECEIVE: &[&str] = &[
    "Sent - phone said done",
    "Stuck on Connecting",
    "Stuck waiting for the computer",
    "Failed / error on the phone",
    "Did not try (computer not listed)",
];

const PHONE_RESULT_SEND: &[&str] = &[
    "Received - file saved on phone",
    "Request shown but transfer failed",
    "No request appeared on the phone",
    "Phone showed an error",
];

const YES_NO: &[&str] = &["Yes", "No", "Not shown"];

const RECEIVE_QUESTIONS: &[Question] = &[
    Question {
        id: "seen",
        text: "Did the lab's computer name appear in the phone's Quick Share list? How fast?",
        options: SEEN_OPTIONS,
    },
    Question {
        id: "phone_result",
        text: "What happened on the phone after tapping it?",
        options: PHONE_RESULT_RECEIVE,
    },
    Question {
        id: "pin_match",
        text: "Did the PIN on the phone match the PIN in the lab?",
        options: YES_NO,
    },
    Question {
        id: "notes",
        text: "Anything else (messages on the phone, Wi-Fi icon changes, other devices listed)?",
        options: &[],
    },
];

const SEND_QUESTIONS: &[Question] = &[
    Question {
        id: "phone_result",
        text: "What happened on the phone?",
        options: PHONE_RESULT_SEND,
    },
    Question {
        id: "prompt_secs",
        text: "If a request appeared, how long after pressing Start?",
        options: &[
            "Under 5 s",
            "5-15 s",
            "15-30 s",
            "More than 30 s",
            "Did not appear",
        ],
    },
    Question {
        id: "pin_match",
        text: "Did the PIN on the phone match the PIN in the lab?",
        options: YES_NO,
    },
    Question {
        id: "notes",
        text: "Anything else (what the phone screen showed, notifications)?",
        options: &[],
    },
];

const OBSERVE_QUESTIONS: &[Question] = &[
    Question {
        id: "wifi_icon",
        text: "While the Quick Share sheet was open, did the phone's Wi-Fi icon disappear or change?",
        options: &["No change", "Wi-Fi icon disappeared", "Did not watch"],
    },
    Question {
        id: "apple_toggle",
        text: "Does the phone have a 'Share with Apple devices' / 'Share with iPhone' option in Quick Share settings? Is it on?",
        options: &["Exists, ON", "Exists, OFF", "Not present"],
    },
    Question {
        id: "notes",
        text: "Other devices visible in the phone's Quick Share list?",
        options: &[],
    },
];

const RECEIVE_SETUP: &[&str] = &[
    "Phone on the same Wi-Fi as this computer, Bluetooth on, screen unlocked.",
    "Phone: Quick Share visibility = Everyone (or 'Everyone for 10 minutes').",
];

const RECEIVE_STEPS: &[&str] = &[
    "Press Start and wait until the lab says 'ready'.",
    "On the phone, open a photo (or the test file) and tap Share > Quick Share.",
    "Tap the computer name the lab shows (QS Lab ...) in the phone's list.",
    "Keep the sheet open up to 60 s. Do not retry more than once.",
    "Back here, press s to stop and answer the questions.",
];

const SEND_SETUP_OPEN: &[&str] = &[
    "Phone on the same Wi-Fi, Bluetooth on, screen unlocked.",
    "Phone: Quick Share visibility = Everyone. Open Quick Share's own screen (Settings > Connected devices > Quick Share, or the Quick Settings tile) so the phone is ready to receive.",
];

const SEND_SETUP_IDLE: &[&str] = &[
    "Phone on the same Wi-Fi, Bluetooth on, visibility = Everyone.",
    "Phone unlocked on the HOME SCREEN - do NOT open Quick Share. The computer must wake it.",
];

const SEND_STEPS: &[&str] = &[
    "Press Start. The lab looks for the phone and sends the file as soon as it finds it.",
    "If a request appears on the phone, check the PIN and tap Accept.",
    "Wait up to 60 s. Press s to stop and answer the questions.",
];

pub const ALL: &[Scenario] = &[
    Scenario {
        id: "E1",
        group: "0 · Baseline",
        title: "Radio check: what the phone sends when you open Quick Share",
        goal: "Records the phone's Bluetooth beacons and mDNS queries and whether it stays on Wi-Fi while the share sheet is open. Nothing is announced by the computer.",
        direction: Direction::Observe,
        engine: Engine::None,
        announce: Announce::None,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 0,
        setup: &[
            "Phone on the same Wi-Fi as this computer, Bluetooth on.",
            "Fill in the phone details first (key p). The IP address helps: phone Settings > Wi-Fi > current network.",
        ],
        steps: &[
            "Press Start and wait 10 s with the phone idle.",
            "Open a photo, tap Share > Quick Share; keep the sheet open for 30 s while watching the Wi-Fi icon.",
            "Close the sheet, wait 10 s, press s to stop and answer the questions.",
        ],
        questions: OBSERVE_QUESTIONS,
    },
    Scenario {
        id: "R1",
        group: "A · Phone → computer",
        title: "Receive: Snaptern as shipped",
        goal: "Baseline. The app's receiver and its mDNS announcement on all real interfaces (Wi-Fi, mobile broadband, IPv6).",
        direction: Direction::Receive,
        engine: Engine::Snaptern,
        announce: Announce::Builtin,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 0,
        setup: RECEIVE_SETUP,
        steps: RECEIVE_STEPS,
        questions: RECEIVE_QUESTIONS,
    },
    Scenario {
        id: "R2",
        group: "A · Phone → computer",
        title: "Receive: Wi-Fi-only announcement + re-announce on phone beacon",
        goal: "Same receiver, announced only with the Wi-Fi IPv4 address and re-announced the moment the phone's Bluetooth beacon is heard.",
        direction: Direction::Receive,
        engine: Engine::Snaptern,
        announce: Announce::WifiOnly,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 0,
        setup: RECEIVE_SETUP,
        steps: RECEIVE_STEPS,
        questions: RECEIVE_QUESTIONS,
    },
    Scenario {
        id: "R3",
        group: "A · Phone → computer",
        title: "Receive: announced through the system's Avahi daemon",
        goal: "Same receiver, announced by Avahi (the system mDNS service) instead of an in-app responder that shares port 5353 with it.",
        direction: Direction::Receive,
        engine: Engine::Snaptern,
        announce: Announce::Avahi,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 0,
        setup: RECEIVE_SETUP,
        steps: RECEIVE_STEPS,
        questions: RECEIVE_QUESTIONS,
    },
    Scenario {
        id: "R4",
        group: "A · Phone → computer",
        title: "Receive: rquickshare (reference implementation)",
        goal: "An independent open-source implementation on the same computer and network. If this works where Snaptern fails, the difference is in Snaptern.",
        direction: Direction::Receive,
        engine: Engine::Rquickshare,
        announce: Announce::Engine,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 0,
        setup: RECEIVE_SETUP,
        steps: RECEIVE_STEPS,
        questions: RECEIVE_QUESTIONS,
    },
    Scenario {
        id: "R5",
        group: "A · Phone → computer",
        title: "Receive: big video, computer waits 45 s before accepting",
        goal: "Keeps the connection idle at the consent step longer than Android's keep-alive timeout, then moves a large file. Tests keep-alives and throughput.",
        direction: Direction::Receive,
        engine: Engine::Snaptern,
        announce: Announce::Builtin,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 45,
        setup: &[
            "Phone on the same Wi-Fi, Bluetooth on, visibility = Everyone.",
            "Pick a video of at least 100 MB on the phone (record ~1 min of 4K if needed).",
        ],
        steps: &[
            "Press Start, share the VIDEO via Quick Share to the lab's computer name.",
            "The lab accepts only after 45 s - leave the phone alone meanwhile.",
            "Wait until the phone says done or fails. Press s to stop and answer the questions.",
        ],
        questions: RECEIVE_QUESTIONS,
    },
    Scenario {
        id: "R6",
        group: "A · Phone → computer",
        title: "Receive: phone's 'Share with Apple devices' turned OFF",
        goal: "Recent Pixel and Galaxy phones leave Wi-Fi when the share sheet opens if sharing with Apple devices is on. Repeats R1 with it off.",
        direction: Direction::Receive,
        engine: Engine::Snaptern,
        announce: Announce::Builtin,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 0,
        setup: &[
            "Phone on the same Wi-Fi, Bluetooth on, visibility = Everyone.",
            "Phone Quick Share settings: turn OFF 'Share with Apple devices' / 'Share with iPhone' (skip this scenario if the option does not exist and say so in the notes).",
        ],
        steps: RECEIVE_STEPS,
        questions: RECEIVE_QUESTIONS,
    },
    Scenario {
        id: "S1",
        group: "B · Computer → phone",
        title: "Send: Snaptern, phone's Quick Share screen open, no Bluetooth",
        goal: "Baseline send when the phone is already discoverable. Isolates discovery and the protocol from the Bluetooth wake-up.",
        direction: Direction::Send,
        engine: Engine::Snaptern,
        announce: Announce::None,
        wake: Wake::None,
        payload: Payload::Small,
        accept_delay: 0,
        setup: SEND_SETUP_OPEN,
        steps: SEND_STEPS,
        questions: SEND_QUESTIONS,
    },
    Scenario {
        id: "S2",
        group: "B · Computer → phone",
        title: "Send: Snaptern with its Bluetooth wake-up, phone idle",
        goal: "The app as shipped: the computer must wake the phone over Bluetooth so it appears on Wi-Fi.",
        direction: Direction::Send,
        engine: Engine::Snaptern,
        announce: Announce::None,
        wake: Wake::Snaptern,
        payload: Payload::Small,
        accept_delay: 0,
        setup: SEND_SETUP_IDLE,
        steps: SEND_STEPS,
        questions: SEND_QUESTIONS,
    },
    Scenario {
        id: "S3",
        group: "B · Computer → phone",
        title: "Send: Snaptern with an aggressive Bluetooth wake-up, phone idle",
        goal: "Wake-up variant: connectable advertisement, service UUID listed, fixed bytes as rquickshare sends, 100 ms interval.",
        direction: Direction::Send,
        engine: Engine::Snaptern,
        announce: Announce::None,
        wake: Wake::Aggressive,
        payload: Payload::Small,
        accept_delay: 0,
        setup: SEND_SETUP_IDLE,
        steps: SEND_STEPS,
        questions: SEND_QUESTIONS,
    },
    Scenario {
        id: "S4",
        group: "B · Computer → phone",
        title: "Send: rquickshare (reference), phone idle",
        goal: "Reference implementation with its own Bluetooth wake-up (bluer) and discovery.",
        direction: Direction::Send,
        engine: Engine::Rquickshare,
        announce: Announce::None,
        wake: Wake::Engine,
        payload: Payload::Small,
        accept_delay: 0,
        setup: SEND_SETUP_IDLE,
        steps: SEND_STEPS,
        questions: SEND_QUESTIONS,
    },
    Scenario {
        id: "S5",
        group: "B · Computer → phone",
        title: "Send: 150 MB file, wait 20 s before accepting on the phone",
        goal: "Long consent wait and a large transfer from the computer: keep-alives and throughput on the sending side.",
        direction: Direction::Send,
        engine: Engine::Snaptern,
        announce: Announce::None,
        wake: Wake::Snaptern,
        payload: Payload::Large,
        accept_delay: 0,
        setup: SEND_SETUP_OPEN,
        steps: &[
            "Press Start. When the request appears on the phone, WAIT 20 s, then Accept.",
            "Wait until the phone says done or fails. Press s to stop and answer the questions.",
        ],
        questions: SEND_QUESTIONS,
    },
    Scenario {
        id: "N1",
        group: "C · Other networks and radios",
        title: "Receive over the phone's hotspot",
        goal: "Takes the home router out of the picture (client isolation, multicast filtering, band steering).",
        direction: Direction::Receive,
        engine: Engine::Snaptern,
        announce: Announce::Builtin,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 0,
        setup: &[
            "Turn on the phone's Wi-Fi hotspot and connect THIS computer to it.",
            "Phone Bluetooth on, visibility = Everyone. ",
        ],
        steps: RECEIVE_STEPS,
        questions: RECEIVE_QUESTIONS,
    },
    Scenario {
        id: "N2",
        group: "C · Other networks and radios",
        title: "Send over the phone's hotspot, phone idle",
        goal: "Send direction without the router.",
        direction: Direction::Send,
        engine: Engine::Snaptern,
        announce: Announce::None,
        wake: Wake::Snaptern,
        payload: Payload::Small,
        accept_delay: 0,
        setup: &[
            "Computer still connected to the phone's hotspot.",
            "Phone unlocked on the home screen, Quick Share not open.",
        ],
        steps: SEND_STEPS,
        questions: SEND_QUESTIONS,
    },
    Scenario {
        id: "N3",
        group: "C · Other networks and radios",
        title: "Receive with the PHONE's Bluetooth off",
        goal: "Whether the phone finds the computer over Wi-Fi alone. Reconnect the computer to the normal Wi-Fi first.",
        direction: Direction::Receive,
        engine: Engine::Snaptern,
        announce: Announce::Builtin,
        wake: Wake::None,
        payload: Payload::None,
        accept_delay: 0,
        setup: &[
            "Computer and phone back on the normal Wi-Fi.",
            "Phone: turn Bluetooth OFF (Quick Share may ask to turn it on - say no and note it).",
        ],
        steps: RECEIVE_STEPS,
        questions: RECEIVE_QUESTIONS,
    },
    Scenario {
        id: "N4",
        group: "C · Other networks and radios",
        title: "Send with the phone's Quick Share screen open and its Bluetooth off",
        goal: "Send direction over Wi-Fi alone. Turn the phone's Bluetooth back on afterwards.",
        direction: Direction::Send,
        engine: Engine::Snaptern,
        announce: Announce::None,
        wake: Wake::None,
        payload: Payload::Small,
        accept_delay: 0,
        setup: &[
            "Phone Bluetooth OFF, on the normal Wi-Fi.",
            "Open Quick Share's own screen on the phone so it is ready to receive.",
        ],
        steps: SEND_STEPS,
        questions: SEND_QUESTIONS,
    },
];

pub fn find(id: &str) -> Option<&'static Scenario> {
    ALL.iter().find(|s| s.id == id)
}
