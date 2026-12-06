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

Text in every image you open in the editor is recognized automatically.
With the **Select** tool, drag over text to select it, or press **Cmd+A** to select all of it.
**Cmd+C**, or **Copy Text** in the right-click menu, copies the selection.
Double-click a line to retype it: Snaptern covers the original and puts editable text in matching colors on top.

## Copy text

**Copy Text** in the editor's toolbar (Shift+Cmd+T) opens the **Recognized Text** panel:

- **Search in text** and step through the matches with **Return** and **Shift+Return**.
- Turn on **Join lines** to copy a paragraph as one line.
- Fix any misread words in the panel before you click **Copy Text**.
- Copy the contents of any **QR code** in the image, or open its link.
- **Redact Sensitive** or **Blur Sensitive** covers what Snaptern finds for you: emails, phone numbers, card numbers, IBANs, IP addresses and web links.

To copy text straight from the screen, press **Alt+Shift+2** (⌥⇧2) and select an area; the text goes right to the clipboard.
On Windows and Linux, use **Ctrl** instead of **Cmd**.

## Languages

English and most Western and Central European languages work out of the box.
Chinese, Japanese and Korean need extra recognition models.
Choose languages in **Settings › Text & Models**: **English** and **Latin / European** are installed; **Chinese & Japanese** and **Korean** work once you put their model files (`chinese.onnx` and `chinese.txt`, or `korean.onnx` and `korean.txt`) in the models folder shown there and reopen Snaptern.
Turn on **Join lines when copying text** there to always copy paragraphs without their line breaks.
