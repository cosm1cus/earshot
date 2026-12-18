# Speech model licenses

Live Captions' own code is MIT-licensed (see `LICENSE`). The speech models it runs are not part of that
license: they are NVIDIA and Silero models, converted to ONNX by the [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)
project, and each keeps its own license.

| Model | Used for | Shipped | License |
|---|---|---|---|
| NVIDIA Nemotron Speech Streaming EN 0.6B (int8, 560 ms) | English captions | in the installer | [NVIDIA Open Model License](https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/) |
| NVIDIA TitaNet Small | speaker labels | in the installer | NeMo toolkit license (Apache 2.0), see [NGC](https://catalog.ngc.nvidia.com/orgs/nvidia/teams/nemo/models/titanet_small) |
| NVIDIA Parakeet TDT 0.6B v3 (int8) | Ukrainian and 24 more languages | downloaded on request | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| Silero VAD | speech detection for the multilingual model | downloaded on request | [MIT](https://github.com/snakers4/silero-vad/blob/master/LICENSE) |

**Nemotron Speech Streaming EN 0.6B** is Licensed by NVIDIA Corporation under the NVIDIA Open Model License.
Model card: <https://huggingface.co/nvidia/nemotron-speech-streaming-en-0.6b>.

**Parakeet TDT 0.6B v3** © NVIDIA Corporation, licensed under CC BY 4.0. The weights were quantized to int8 and
exported to ONNX by sherpa-onnx; no other changes. Model card: <https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3>.

**TitaNet Small** © NVIDIA Corporation. Model card: <https://catalog.ngc.nvidia.com/orgs/nvidia/teams/nemo/models/titanet_small>.

**Silero VAD** © Silero Team, MIT License. <https://github.com/snakers4/silero-vad>.

The licenses of the Rust crates compiled into the app are listed in `THIRD-PARTY-NOTICES.html`, attached to each release.
