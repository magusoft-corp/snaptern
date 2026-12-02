# Nearby sharing: Quick Share and AirDrop

Date: 2026-11-29.
Scope: how Snaptern can send screenshots and recordings to nearby devices and receive files from them, offline, on the local network; what was built (`crates/share`, `crates/app/src/nearby.rs`) and what a human still has to test.

## 0. Summary

Google's Quick Share (formerly Nearby Share) is the only cross-vendor protocol that desktop software can speak today without special hardware.
Its Wi-Fi LAN variant is fully understood from two open-source implementations: NearDrop (Swift, macOS) and rquickshare (Rust, Linux).
Snaptern implements it from scratch in about 3,800 lines of Rust including tests: mDNS discovery and announcement, the UKEY2 key exchange, the AES-CBC/HMAC SecureMessage layer, the payload layer, and the send and receive state machines.
It interoperates with rquickshare in both directions (section 6), which is the strongest evidence available without a phone.

AirDrop needs Apple's AWDL Wi-Fi link.
On macOS Snaptern hands files to the system AirDrop window; on Linux it can drive OpenDrop when an AWDL interface (OWL) is up; on Windows it is impossible.

## 1. Sources

| Source | Licence | Used for |
|---|---|---|
| NearDrop, <https://github.com/grishka/NearDrop>, `PROTOCOL.md`, `NearbyShare/*.swift`, `ProtobufSource/*.proto` | Unlicense | Protocol description, message order, key schedule, PIN algorithm, endpoint info layout, protobuf field numbers |
| rquickshare, <https://github.com/Martichou/rquickshare>, `core_lib/src/hdl/{inbound,outbound,mdns,blea,ble}.rs`, `utils.rs` | GPL-3.0 | Cross-check of the above, BLE wake-up advertisement, "Temporarily visible" mode, coordinate encoding (`to_signed_bytes_be`), interop testing |
| Google UKEY2, <https://github.com/google/ukey2> (README) | Apache-2.0 | UKEY2 handshake and derivation of the auth string and next-protocol secret |
| Chromium `third_party/securemessage` and `d2d_crypto_ops.cc` | BSD | SecureMessage keys (as cited by NearDrop) |
| OpenDrop, <https://github.com/seemoo-lab/opendrop>, `opendrop/cli.py` | GPL-3.0 | `find` / `send` command line and its output format |
| OWL, <https://github.com/seemoo-lab/owl> | GPL-3.0 | AWDL on Linux: needs a Wi-Fi card with monitor mode and frame injection, root |
| Apple `NSSharingService` (`NSSharingServiceNameSendViaAirDrop`) | — | macOS AirDrop window |
| Google Store, "Quick Share with iPhone" and press coverage (TechCrunch, 9to5Google, 2025-11-20) | — | Pixel 10 Quick Share ↔ AirDrop interop |
| European Commission DMA interoperability specification decisions (2025-03-19), heise.de reports | — | Wi-Fi Aware in iOS 26, AirDrop alternatives |

No source code was copied.
The implementation follows the protocol notes; field numbers come from Google's `.proto` files as collected by NearDrop.
Snaptern is GPL-3.0-or-later, so adapting rquickshare would also have been allowed; a separate implementation was chosen to avoid tokio, prost/protoc and Bluetooth stacks (section 5).

## 2. Quick Share over Wi-Fi LAN

### 2.1 Roles and discovery

The receiver is the server: it listens on a TCP port and announces `_FC9F5ED42C8A._tcp.local.` (the first six bytes of `SHA256("NearbySharing")`).
The instance name is URL-safe base64 of ten bytes: `0x23`, a four-character endpoint ID, the service ID `FC 9F 5E`, and two zero bytes.
The TXT record `n` holds the *endpoint info*: one bit-field byte (3 bits version, 1 bit hidden, 3 bits device type: 1 phone, 2 tablet, 3 laptop), 16 random bytes (stand-ins for Google's encrypted certificate metadata), a length byte and the UTF-8 device name.

Android does not announce itself all the time, even in "Everyone" mode.
It waits for a BLE advertisement with service UUID `FE2C` and service data `FC 12 8E 01 42 00…` plus ten random bytes, sent by a device that wants to share (rquickshare `blea.rs`).
Without that advertisement an Android phone only shows up while its Quick Share screen is open.

### 2.2 Handshake

All frames are protobuf messages prefixed with a 4-byte big-endian length.

1. Client → server: `OfflineFrame` CONNECTION_REQUEST with the endpoint info and medium WIFI_LAN.
2. UKEY2 (`ukey.proto`): ClientInit (version 1, 32 random bytes, commitment `SHA512(ClientFinished)` for cipher P256_SHA512, next protocol `AES_256_CBC-HMAC_SHA256`), ServerInit (version 1, random, cipher, P-256 public key as `GenericPublicKey`), ClientFinished (client public key).
   Coordinates are big-endian two's-complement integers, so a leading `00` appears when the top bit is set and leading zeros may be missing; Snaptern accepts any length up to 32 significant bytes.
3. Derived secret: `SHA256(x of the ECDH point)`.
   Auth string and next secret: HKDF-SHA256 with salts `"UKEY2 v1 auth"` / `"UKEY2 v1 next"` and info `ClientInit ‖ ServerInit` (raw messages).
   D2D keys: HKDF(next, `SHA256("D2D")`, `"client"` / `"server"`).
   Encryption and signing keys: HKDF(D2D key, `SHA256("SecureMessage")`, `"ENC:2"` / `"SIG:1"`).
4. The PIN is `|Σ signed(byte_i) · 31^i| mod 9973` over the auth string, printed with four digits.
5. Both sides send a plaintext CONNECTION_RESPONSE (accept).
   Snaptern's receiver sends its own before reading the sender's, which works whichever side waits.

### 2.3 Encrypted phase

Every frame is a `SecureMessage`: HMAC-SHA256 over `HeaderAndBody`, AES-256-CBC with PKCS#7 and a random IV, header metadata `GcmMetadata {DEVICE_TO_DEVICE_MESSAGE, version 1}`, and inside a `DeviceToDeviceMessage` with a per-direction sequence number starting at 1.
Sharing messages (`wire_format.proto`) travel as BYTES payloads: the whole message, then an empty chunk flagged LAST_CHUNK.
Order: both send PAIRED_KEY_ENCRYPTION (random bytes; real content needs Google account certificates), both answer PAIRED_KEY_RESULT = UNABLE, the sender sends INTRODUCTION (file names, sizes, MIME types, payload IDs), the receiver answers RESPONSE ACCEPT or REJECT, the sender streams FILE payload chunks (512 KiB) and a final empty LAST_CHUNK per file, then DISCONNECTION.
Both sides send KEEP_ALIVE every 10 seconds of silence; Android drops quiet connections.

## 3. AirDrop and what changed in 2025–2026

* **macOS:** `NSSharingService(named: .sendViaAirDrop).perform(withItems:)` opens the system window. Receiving is done by macOS itself (files land in Downloads), so Snaptern only documents it.
* **Linux:** OpenDrop speaks AirDrop's HTTPS protocol over AWDL, which only the OWL daemon provides, and only on Wi-Fi chips that support monitor mode and frame injection, running as root. `opendrop find` prints `Found  index N  ID <12 hex>  name <name>` and writes its discovery report when interrupted; `opendrop send -r <ID> -f <file>` then sends one file. Apple devices must be set to "Everyone for 10 minutes".
* **Windows:** no AWDL implementation exists.
* **Pixel 10 Quick Share ↔ AirDrop (November 2025):** Google added AirDrop interop to Pixel 10 phones; it works only while the Apple device is in "Everyone for 10 minutes". Google implemented AirDrop on the phone; nothing about it is usable from a desktop app.
* **EU Digital Markets Act (March 2025 decision):** Apple must support Wi-Fi Aware 4.0 in iOS 26 (and 5.0 later) and allow third-party AirDrop alternatives. Wi-Fi Aware is a phone-to-phone NAN radio mode, not available to desktop apps on Linux or Windows through any portable API today, so it does not change what Snaptern can do now. Worth revisiting if Apple ships a documented Wi-Fi Aware file-transfer path that macOS apps can use.

## 4. What Snaptern does

| Feature | macOS | Windows | Linux |
|---|---|---|---|
| Send to Quick Share devices | ✓ | ✓ | ✓ |
| Receive from Quick Share devices (Off / 10 minutes / Always) | ✓ | ✓ | ✓ |
| Wake Android over Bluetooth | — | — | ✓ (BlueZ) |
| Send / receive by QR code (browser page on the LAN) | ✓ | ✓ | ✓ |
| AirDrop send | System window | — | OpenDrop + OWL only |
| AirDrop receive | By macOS | — | — |

UI: a "Share Nearby" window (editor toolbar, video export sheet, Home cards) lists devices as they appear with a coloured initial and a device-type badge, shows Connecting / Waiting · PIN / Sending (progress) / Sent / Declined, and a stop button on running transfers.
Incoming requests open a small always-on-top panel with the sender, files, PIN and Accept / Decline, then progress and Show in Folder / Open.
The tray menu has a "Receive from Nearby Devices" check item; Settings › Sharing sets visibility, device name, the save folder and whether images and videos open in Snaptern.

Safety: received names are reduced to their last path component and stripped of reserved characters, files are created with `create_new` and a " (2)" suffix instead of overwriting, chunks must arrive in order and match the announced size, partial files are deleted on failure, frames over 5 MiB are refused, and text, links and Wi-Fi credentials are declined (Snaptern only accepts files).

## 5. Design decisions and costs

* **No async runtime.** Blocking sockets on plain threads; one thread per connection, one listener thread, and the mDNS daemon thread. Reads wake every 500 ms to send keep-alives and notice cancellation.
* **Crypto from `ring`**, which the update check already links through rustls; only the AES block cipher (`aes` 0.8) is new.
* **Hand-written protobuf codec** (about 600 lines including tests) instead of prost + protoc in the build.
* **mDNS with `mdns-sd`** (pure Rust, own thread). Virtual interfaces (Docker, VPN, VM bridges) are excluded, and a peer's addresses are tried in order with the ones on this computer's subnets first; the interop run showed peers announcing bridge addresses.
* **Lazy everything.** No thread, socket or daemon exists while the sheet is closed and receiving is off; discovery stops when the sheet closes; "10 Minutes" stops by itself.

Measured on x86_64 Linux with the workspace release profile (thin LTO, strip, `panic = "abort"`):

| | Size |
|---|---|
| Minimal binary using the same `ring` primitives | 585 KB |
| Same binary with `snaptern-share` (send, receive, discovery) | 1,587 KB |
| Growth (upper bound; std and `log` are shared with the app) | ≈ 1.0 MB |

New crates in the app graph: `mdns-sd`, `flume`, `spin`, `mio`, `socket-pktinfo`, `if-addrs`, `aes`, `cipher`, `inout`, `crypto-common`, `generic-array`, `typenum`. All MIT, Apache-2.0 or BSD-3-Clause.

Memory: with sharing off, nothing is allocated and no thread exists (idle RSS unchanged).
A test process with the receiver on used 3.6 MB RSS in total with 3 threads; with discovery running 3.7 MB and 3 threads, so the cost of either is well under 2 MB.

## 6. Tests

* **Known vectors** (`crates/share/src/crypto.rs`): RFC 5869 HKDF case 1, RFC 4231 HMAC case 2, NIST SP 800-38A CBC-AES256, the documented salts, and the full UKEY2 key schedule and PIN for a fixed secret, computed independently with Python's `hmac`/`hashlib` (secret = bytes 0…31, ClientInit = `client-init-bytes`, ServerInit = `server-init-bytes`, PIN 1670).
* **Codec tests:** protobuf varints and fields from the protobuf spec, round trips of every frame kind, RFC 4648 base64.
* **Loopback end to end** (`crates/share/tests/loopback.rs`): Snaptern sends to its own receiver over 127.0.0.1 with the full protocol; a 3 MB file, an exact chunk multiple, a tiny and an empty file arrive bit-identical, both sides show the same PIN, a taken name gets " (2)"; declining, cancelling, an unreachable port and garbage connections are covered. An mDNS announce-and-discover test is `#[ignore]`d for CI without multicast and passes on a normal network.
* **Interop with rquickshare 0.11.5** (patched only to allow discovering its own host): Snaptern → rquickshare and rquickshare → Snaptern, over real mDNS and TCP, a 2.3 MB random file and a small text file each way, SHA-256 identical, PINs matching on both sides.

### What a human must test (no phone was available)

1. Android phone, Quick Share set to *Everyone*, Quick Share screen open: it appears in Share Nearby; send a screenshot; PINs match; the phone accepts; the file opens in Photos.
2. Same, but the phone declines: the tile shows Declined.
3. Send a 200 MB recording to the phone: progress moves, the transfer survives more than a minute (keep-alives), Sent at the end.
4. Turn on Receive (tray); on the phone choose Quick Share in a share menu: this computer appears with the chosen name and a laptop icon; send a photo and a video; Accept; both open in Snaptern; Decline once and check nothing is written.
5. Cancel from the phone during a large transfer: the panel reports it and no partial file remains.
6. Chromebook and Windows Quick Share app as senders and receivers.
7. A Samsung phone (Samsung's Quick Share has its own visibility rules).
8. Two network cases: a home router, and a network with Docker or a VPN active on the computer.
9. "10 Minutes" turns itself off and the tray check mark follows.
10. macOS: AirDrop… opens the system window with the file; Windows and Linux show the unavailable note.
11. Linux with OpenDrop and OWL on a supported card: Apple devices in "Everyone for 10 minutes" appear and receive a file.

## 7. Field test with a Galaxy S24 (2026-11-30)

The Quick Share lab (`tools/quickshare-lab`) ran 14 guided attempts with a Galaxy S24 (Android 17, One UI) on a UniFi Wi-Fi network and recorded decrypted frames, mDNS packets, Bluetooth beacons and phone reachability.
Hotspot and Bluetooth-off scenarios were skipped.

| Finding | Evidence | Change |
|---|---|---|
| The phone sends its own `Response(Accept)` before or after its Introduction, at random | 3 of 8 receive connections had it first; Snaptern aborted with "expected an introduction" (the "fails, then works on retry" pattern) | Both sides skip interleaved sharing frames; paired-key frames are accepted in either order |
| The phone sends PROGRESS_UPDATE (sharing type 7) and BANDWIDTH_UPGRADE_RETRY (offline type 12) | Every receive; a 500 MB transfer with both completed | Ignored, as before |
| The phone announces itself hidden until it hears the FE2C wake-up beacon, even when set to Everyone | Never visible without a beacon; visible after one | The share window says hidden phones appear once woken |
| BlueZ's default 1.28 s advertising interval wakes the phone slowly | Snaptern 14–28 s, rquickshare about 3 s; a 32-byte connectable variant went out as extended advertising and never woke it | Wake-up at 100 ms; a test keeps the beacon within 31 bytes |
| A phone that stops waiting for its user sends `Response` and hangs up before the closing empty chunk | Snaptern dropped the answer and reported "closed the connection" | BYTES payloads complete at their announced size; senders wait at most 60 s for the answer and say why it ended |
| With "Share with Apple devices" on, the phone leaves Wi-Fi while its share sheet is open | It stopped answering pings for 20–72 s; with the option off it found the computer in 3–10 s | Receive settings suggest reopening the sheet or turning the option off |

Keep-alives were not a cause: the phone sends one every 5 s and counts any frame as a sign of life.
Still to confirm on the phone: the lab's round-2 scenarios (V1–V9) cover each change above.

## 8. Open issues

* **BLE wake-up** is built on Linux (`crates/share/src/ble.rs`, BlueZ `LEAdvertisingManager1` over zbus, broadcast with service UUID `FE2C` and the 24-byte "sharing" service data). Tested with two Samsung phones (November 2026): both announced themselves over mDNS within seconds, as hidden because they were set to Contacts, which the share window now explains. macOS has no public API for service data; Windows has `BluetoothLEAdvertisementPublisher` (not built).
* **No AirDrop on most Linux laptops.** AWDL needs monitor mode and frame injection (OWL); cards such as Qualcomm QCNFA765 (`ath11k`) only offer managed/AP/P2P, so no bundled software can provide AirDrop there. The QR-code page (`crates/share/src/web.rs`) is the replacement for Apple devices in both directions.
* Android sometimes withdraws its mDNS record while visible; devices may disappear and reappear in the list.
* Quick Share's QR-code flow and "Your devices" / contacts visibility need Google account certificates and are out of scope.
* Received text and links are declined rather than saved.
