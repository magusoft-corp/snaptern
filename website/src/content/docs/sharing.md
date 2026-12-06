---
title: Share with nearby devices
sidebarLabel: Nearby sharing
description: Send screenshots and recordings to nearby phones and computers with Quick Share, a QR code or AirDrop, and receive files over Wi-Fi without an account.
section: Using Snaptern
order: 15.5
---

Snaptern sends and receives files over your Wi-Fi network with **Quick Share**, so it works with Android phones and tablets, Chromebooks and Windows PCs that have Quick Share.
Any phone, iPhone or Mac can use a QR code instead, and a Mac can also use AirDrop.
Nothing goes through the internet, and no account is needed.

## Send with Quick Share

Click **Share Nearby** in the image editor's toolbar or on a recent capture in Home, or **Share…** after a video export.
From the image editor, Snaptern sends the image with your markup as a PNG.

The **Share Nearby** window lists devices as it finds them.
Click one, check that both screens show the same PIN, and wait for the other person to accept; they have a minute.
Closing the window doesn't stop a transfer that is running; Snaptern tells you when it's done.

The other device must be on the same Wi-Fi network, with Quick Share set to share with **Everyone**.
On Linux with Bluetooth on, nearby Android phones and tablets set to Everyone appear by themselves.
Otherwise, open Quick Share on the device you want to send to.
If a device nearby is hidden, for example because it only takes files from contacts, the window says so.

## Send with a QR code

![Share Nearby window showing a QR code to scan with a phone](../../assets/screens/nearby-qr.png)

For an iPhone, an iPad, a Mac or any other phone, click **QR Code** in the **Share Nearby** window and scan the code with the other device's camera.
It opens a page served by your computer: tap **Save** to download the file, or on an iPhone touch and hold a picture and choose **Save to Photos**.
**Copy Link** copies the page's address, to open it on a computer.
The device must be on the same Wi-Fi network, and the page stops when you close the window.

## Receive with Quick Share

Turn on **Receive from Nearby Devices** in the tray menu, or set **Visible to nearby devices** in **Settings › Sharing**:

- **Off** (the default): nobody can send files to this computer.
- **10 Minutes**: visible for 10 minutes, counted again from each incoming transfer, and off again when Snaptern restarts.
- **Always**: visible while Snaptern runs.

The tray item turns on **10 Minutes**, or **Always** if that's what Settings has.
On the phone, choose Quick Share in its share menu and pick this computer by its **Device name**.

A small window shows who is sending, the file names and sizes, and a PIN to compare with the sender's screen.
Click **Accept** or **Decline**; closing the window declines.
Files go to Downloads, or to the folder in **Save received files to**.
With **Open received images and videos** on (the default), images and videos open in Snaptern right away; otherwise the window offers **Open** and **Show in Finder** (**Show in Explorer** or **Show in Files**).

## Receive with a QR code

Choose **Receive with QR Code…** in the tray menu, or click **Show QR Code…** in **Settings › Sharing**, and scan the code with the phone's camera.
On the page that opens, tap **Choose Files** and pick photos, videos or files.
They are saved in the same folder as Quick Share files and listed in the window, which receives only while it's open.
Anyone who sees the code can send, so nothing opens by itself: click **Open** to open the photos and videos in Snaptern.

## AirDrop

On a Mac, **AirDrop…** in the **Share Nearby** window opens the system's AirDrop window, and files sent to your Mac arrive in Downloads as usual.
On Linux, AirDrop needs OpenDrop and the OWL driver on a Wi-Fi card that supports it; when both run, AirDrop devices appear in the **Share Nearby** list.
Most laptop Wi-Fi cards can't do this, and **Settings › Sharing** tells you when yours can't.
AirDrop isn't possible on Windows.
Where AirDrop doesn't work, use the QR code.

## Sharing settings

![Sharing settings with visibility, device name, download folder and the QR code option](../../assets/screens/settings-sharing.png)

| Setting | What it does |
|---|---|
| **Visible to nearby devices** | **Off**, **10 Minutes** or **Always**, with the name this computer is visible as. |
| **Device name** | The name other devices show; empty uses the computer's name. |
| **Save received files to** | Where received files go. |
| **Open received images and videos** | Opens them in Snaptern's editor, ready to mark up. |
| **Receive with a QR code** | **Show QR Code…** opens the code for phones without Quick Share. |
| **AirDrop** | Whether AirDrop works on this computer, or why not. |
| **Connection help** | How devices find each other, and the firewall ports. |

## Firewall

If a firewall is on, allow TCP ports 47823 (Quick Share) and 47824 (the QR code pages), and UDP port 5353 (finding devices).
Snaptern keeps these ports unless another app already uses them, so a rule keeps working; with `ufw`, for example:

```bash
sudo ufw allow 47823:47824/tcp
sudo ufw allow 5353/udp
```

## If a phone doesn't list this computer

- Check that both are on the same Wi-Fi network and that this computer is visible.
- Close and reopen the phone's share sheet.
- Turn off sharing with iPhones and Macs in the phone's Quick Share settings, so it stays on Wi-Fi.

Only devices on your network can see this computer, nothing arrives over Quick Share without your **Accept**, and each QR code page has a random address.
