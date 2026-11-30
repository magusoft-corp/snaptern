# Quick Share lab

Guided test scenarios for Snaptern's Quick Share support on Linux.
The tester follows each scenario on a phone; the lab records what happened on the radio and on the wire.

```sh
tools/quickshare-lab/run.sh          # builds, starts and opens http://127.0.0.1:7878
tools/quickshare-lab/run.sh --new    # start a new session folder
```

What runs depends on the scenario: Snaptern's receiver or sender (`crates/share`) with different mDNS announcers (built-in mdns-sd, Wi-Fi-only mdns-sd, Avahi over D-Bus) and Bluetooth wake-ups, or rquickshare's `rqs_lib` as an independent reference engine (`rqs-driver/`).

Recorded per attempt in `~/.local/share/snaptern-qs-lab/sessions/<session>/<scenario>-a<n>/`:

| File | Content |
|---|---|
| `events.jsonl` | Every event: Quick Share frames (decrypted, file data left out), mDNS packets about Quick Share or from the phone, Bluetooth FE2C/FEF3 beacons, phone reachability, engine logs |
| `summary.json` | Milestones (found, request, PIN, accepted, done), counters, warnings |
| `answers.json` | What the tester saw on the phone |
| `env.json` | Network interfaces, routes, Wi-Fi link, Bluetooth adapter |
| `wifi.pcap`, `hci.btsnoop` | Only after "Enable packet capture" (copies tcpdump and btmon into the lab folder with capture rights; asks for the password once) |

The phone's IP is learned from its mDNS queries when not entered; the lab then pings it every second to notice when the phone leaves Wi-Fi.
Turn off receiving in the Snaptern app while testing, or the phone also lists it.
