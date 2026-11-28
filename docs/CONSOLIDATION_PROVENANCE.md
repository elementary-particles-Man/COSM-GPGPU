# COSM-GPGPU consolidation provenance

The canonical runtime is under `crates/`. Source that is applicable but not yet dependency-compatible with the standalone workspace is preserved verbatim under `appendix/` and is included in the full-source export.

| Corpus | Source revision | Destination | Status |
|---|---|---|---|
| COSM-Coder tensor kernels | `2ba61cd1277472dd809a9ae18cbf2c461679ee1f` | `appendix/cosm-coder/tensor-kernels` | preserved verbatim; dependency reconciliation pending |
| COSM-Coder Vulkan runtime | `2ba61cd1277472dd809a9ae18cbf2c461679ee1f` | `appendix/cosm-coder/vulkan-runtime` | preserved verbatim; workspace integration pending |
| COSM-KAIRO GPU/AEGIS/packet assets | `d78b546e024db91f13d53cd11510f4a8f50ce569` | `appendix/cosm-kairo` | preserved verbatim; platform/security adapter integration pending |
| COSM-Xwin Vulkan backend | local source at consolidation | `crates/cosm-gpgpu-vulkan` | canonical hosted Vulkan implementation |
| COSM-OS GPGPU boundary | local source at consolidation | `crates/cosm-gpgpu-vulkan` | native boundary reference |

CSE-Mail and private/confidential material were excluded. Existing source repositories had unrelated uncommitted changes and were not modified.
