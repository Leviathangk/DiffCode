# CZstd

The decompressor of [Zstandard](https://github.com/facebook/zstd) 1.5.7 in one file, for the records Codex packs once they
are a week old (macOS has no zstd of its own). BSD license, see `LICENSE`.

`zstddeclib.c` is not edited here. It was made from `zstd-1.5.7.tar.gz`
(SHA-256 `eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3`) in its `build/single_file_libs`:

```
python3 combine.py -r ../../lib -x legacy/zstd_legacy.h -o zstddeclib.c zstddeclib-in.c
```

`include/CZstd.h` declares the few functions DiffCode calls.
