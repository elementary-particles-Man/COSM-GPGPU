# COSM-GPGPU

Independent shared computation runtime for COSM products.

Execution order is Vulkan GPU-resident computation, SIMD/AVX fallback, then scalar reference computation. Platform adapters remain outside this repository: COSM-OS BAREMETAL uses a no-std boundary, while Linux and Xwin use the hosted Vulkan crate.

The repository does not contain CSE-Mail, private keys, credentials, or confidential CSE implementation.

Initial resident-memory planning capacity is 256 MiB and may expand through the platform adapter.
