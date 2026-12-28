# Offline text recognition

This component contains unmodified mobile PP-OCRv5 Chinese / English text
detection and recognition models, distributed in ONNX format by RapidAI.
The recognizer's character dictionary is embedded in the model metadata.

- [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) and
  [RapidOCR](https://github.com/RapidAI/RapidOCR) are distributed under
  the Apache License, Version 2.0. See LICENSE-APACHE.
- [RapidAI model distribution, v3.10.0](https://www.modelscope.cn/models/RapidAI/RapidOCR/files)
  supplies ch_PP-OCRv5_det_mobile.onnx and ch_PP-OCRv5_rec_mobile.onnx,
  renamed det.onnx and rec.onnx.
- [ONNX Runtime 1.24.4 for Windows x64](https://pypi.org/project/onnxruntime/1.24.4/)
  is copyright Microsoft Corporation and distributed under the MIT license.
  See LICENSE and ThirdPartyNotices.txt.

gloamere-image performs preprocessing, geometry, text layout and decoding
locally. No third-party network service is needed at runtime.
