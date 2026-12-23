# toolbox-emoji

Offline two-tier smart emoji search engine for Sean Toolbox:

- **Tier 1 (0 ms lexical search)**: Embedded Unicode 16.0 base catalog + curated Unicode symbols & kaomoji, CLDR English and Simplified Chinese labels/keywords, full and initial pinyin matching, Chinese colloquial/meme aliases, GitHub/Slack `:shortcode:` and Gitmoji developer keywords, fuzzy matching, and personal frecency/favorites/custom aliases persisted in `emoji/state.json`.
- **Tier 2 (on-demand offline semantic search)**: Pure-Rust ONNX inference via `tract-onnx` supporting selectable int8 multilingual models (`Snowflake/snowflake-arctic-embed-m-v2.0` balanced default, `onnx-community/bge-m3-ONNX` highest precision, `Xenova/multilingual-e5-small` lightweight) with SentencePiece Unigram tokenization + fullwidth NFKC folding, parallel `seq=64` corpus vector indexing, fast `seq=32` query inference, z-score calibrated confidence filtering, Hugging Face / mirror download with cancellation, and Reciprocal Rank Fusion (RRF) blending with lexical results.
- **Native color rasterization**: Shapes and rasterizes platform color emoji fonts (`Segoe UI Emoji`, `Noto Color Emoji`, `Apple Color Emoji`) via `fontdb` and `swash` with an LRU bitmap cache.
- **Cross-platform output**: Clipboard copy with best-effort auto-paste (Windows `SendInput` Unicode injection, macOS Accessibility `Cmd+V`, graceful copy fallback on Linux Wayland).

## Data regeneration

```sh
uv run --with pypinyin python scripts/generate_emoji_data.py
```

Data is derived from Emojibase (MIT) / Unicode CLDR.
