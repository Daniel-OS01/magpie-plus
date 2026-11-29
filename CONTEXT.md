# Magpie Plus OCR and local search

- **OCR engine** is the selected backend. Magpie supports stock PP-OCRv4 and PP-OCRv6, system Tesseract with Hebrew and English, and local Rivok ONNX.
- **OCR revision** identifies the engine and the version of its recognition pipeline. Each indexed image, scanned PDF or video shot records the revision that produced its text separately from the last attempted revision. A failed attempt leaves earlier text searchable.
- **Hebrew normal form** removes niqqud and abbreviation marks and folds final letters for keyword comparison. Maqaf separates words. Indexed content retains the OCR text in logical order.
- **Prefix-stripped form** removes up to two leading Hebrew prefix letters and leaves at least three letters. This heuristic is bounded and does not model Hebrew morphology.

See [the engine decision and Windows build instructions](docs/adr/0001-hebrew-ocr-engines.md).
