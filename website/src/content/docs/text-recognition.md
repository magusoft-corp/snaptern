---
title: Text recognition, QR codes and redaction
sidebarLabel: Text recognition (OCR)
description: Select and copy text from any screenshot with offline OCR, decode QR codes and automatically redact emails, phone and card numbers in Snaptern.
section: Using Snaptern
order: 12
---

![Recognized Text panel with search, QR code and redaction buttons](../../assets/screens/editor-ocr.png)

Snaptern recognizes text with PaddleOCR (PP-OCRv5) running on your computer.
Nothing is sent anywhere.

## Live Text

Text in every screenshot is recognized automatically.
Drag over it to select and copy it, or double-click a line to edit it.

## Copy text

**Copy Text** in the editor opens the **Recognized Text** panel:

- Search the text and step through matches.
- Turn on **Join lines** to copy a paragraph as one line.
- Copy the contents of any **QR code** in the image, or open its link.
- **Redact** or **Blur** sensitive text: Snaptern finds emails, phone numbers and card numbers for you.

To copy text straight from the screen, press **Alt+Shift+2** (⌥⇧2) and select an area.

## Languages

English and European languages work out of the box.
Chinese, Japanese and Korean need extra recognition models.
Choose languages in **Settings › Text Recognition & AI**: **English** and **Latin / European** are installed; **Chinese & Japanese** and **Korean** work once you put their model in the **Models folder** shown there.
