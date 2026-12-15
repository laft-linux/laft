
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(activate)* Render filesystems and swap into /etc/fstab - ([d41a822](https://github.com/laft-linux/laft/commit/d41a82221d3510d619435d90b20bcca6d017608c))
- *(activate)* Run live switches as journaled, resumable steps - ([ebbe41d](https://github.com/laft-linux/laft/commit/ebbe41da5b0bb121917829ffe50ddea2c2122f17))
- *(activate)* Name the packages the initramfs takes programs from - ([0d962c9](https://github.com/laft-linux/laft/commit/0d962c9dae50ec15c503db1a3085758f60d91f99))
- *(activate)* Check the configuration without reading state - ([89bff4b](https://github.com/laft-linux/laft/commit/89bff4ba6fdda07a3008b22be692ac6c9cb4b32d))
- *(activate)* Start boot trials and mark generations good - ([229f6a6](https://github.com/laft-linux/laft/commit/229f6a63761dc1f86666c3e79b103dccdec6f509))
- *(activate)* Install boot files and render the boot menu - ([cfe6c76](https://github.com/laft-linux/laft/commit/cfe6c764a439d67396a81b12129c4ad953c133bd))
- *(activate)* Assemble generations with triggers and initramfs - ([2d4cbea](https://github.com/laft-linux/laft/commit/2d4cbea97ef90d58f98b69cee3b8f642c705f760))
- *(activate)* Reconcile the live /etc and activate at boot - ([8e884a0](https://github.com/laft-linux/laft/commit/8e884a0143efa8977d7dee7f7bcbeb17d73ad113))
- *(activate)* Render the static /etc tree of a generation - ([cc1e1d0](https://github.com/laft-linux/laft/commit/cc1e1d0ecb67cf1b51c39097c7f43ed4a9cc3c50))
- *(activate)* Declare accounts and write the account databases - ([84d299c](https://github.com/laft-linux/laft/commit/84d299c93ca2ed9e8136f8072dfb84199745d99e))
- *(store)* [**breaking**] Record the option values of every package - ([12cd43b](https://github.com/laft-linux/laft/commit/12cd43bdef517d85017b92c2f3731ce0f0d452f0))
- Package options in recipes, metadata and build keys - ([88fbc39](https://github.com/laft-linux/laft/commit/88fbc3920a0717c058904dc7820a1acc5cef3e69))

### 🐛 Bug Fixes

- *(activate)* Verify ownership before granting privileges - ([b03dcd1](https://github.com/laft-linux/laft/commit/b03dcd17397f83d337eb0310d62f3d86c6d605db))
- *(activate)* Tolerate an unmapped owner id - ([2024bd5](https://github.com/laft-linux/laft/commit/2024bd5e1b0b2d2beb63a24475e5006056b90542))
- *(activate)* Sweep only laft's install temporaries - ([7fb4969](https://github.com/laft-linux/laft/commit/7fb4969e74fcb24398f411269c7ea17c15182964))
- *(activate)* Sweep interrupted boot installs from the ESP - ([d263026](https://github.com/laft-linux/laft/commit/d2630267bbb3d9f7c9e9bdc92cf849c0495e06e9))
- *(activate)* Require root in immutable account sets - ([820b730](https://github.com/laft-linux/laft/commit/820b730740801d52ee70f9773d9c9a2e31c2a83b))
- *(activate)* Reconcile services in the initial mount namespace - ([e8fee46](https://github.com/laft-linux/laft/commit/e8fee46393d3592600880ade78109d935b274f7b))
- *(activate)* Detect boot drivers below the install root - ([73b23ad](https://github.com/laft-linux/laft/commit/73b23ad67d34a19b7881b0012573b0531cc7fee7))
- *(activate)* Report every view link that could not be switched - ([18ec5cf](https://github.com/laft-linux/laft/commit/18ec5cf432ebc838dd22fc0cc17bd3bf0813d9f6))
- *(activate)* Name every filesystem that needs an initrd package - ([06ae3d3](https://github.com/laft-linux/laft/commit/06ae3d32fd09b32ec88a8ed8c4febdd0f257a8aa))
- *(activate)* Sync the directory of a replaced activation link - ([daaab13](https://github.com/laft-linux/laft/commit/daaab13f185eff73ffc04386ce8c829db1d484dc))
- *(activate)* Warn on every kept copy and refuse dotted /etc paths - ([ccc1e7a](https://github.com/laft-linux/laft/commit/ccc1e7a701e691d0eeb7415efd29c0cc96047124))
- *(activate)* Tighten recorded ids, short shadow lines and admins - ([954f2d8](https://github.com/laft-linux/laft/commit/954f2d8cb5bd09f908e9bfb30ff6674f81b0b845))
- *(activate)* Read the boot menu settings of older generations - ([7232eb2](https://github.com/laft-linux/laft/commit/7232eb23d636cff4c1ac4c61b657ad80ff41a3d4))
- *(activate)* Read short account database lines with a warning - ([9d976c0](https://github.com/laft-linux/laft/commit/9d976c0ab0b1d5e4e511887a5dc7d01d3299ae0e))
- *(activate)* Replace emptied directories Laft created in /etc - ([7dbd301](https://github.com/laft-linux/laft/commit/7dbd3015b9a418e36487f501089bcaa0524aa683))
- *(activate)* Fall back to generic drivers without host modules - ([1754318](https://github.com/laft-linux/laft/commit/1754318899e66c9c56277b3e2da0eca2daeec80e))
- *(activate)* Refuse explicit ids that a kept account holds - ([c8caf79](https://github.com/laft-linux/laft/commit/c8caf79c642c2c3b4bd345fbedc968cb7ebf88ff))
- *(activate)* Never make unowned privileged copies setuid - ([9248d0e](https://github.com/laft-linux/laft/commit/9248d0e33e00fcec141d4bedd065b178232f2b2c))
- *(activate)* Validate identity values, loader and TOML integers - ([02a0cfe](https://github.com/laft-linux/laft/commit/02a0cfe28eef176396629eabd3ebb1a4313a5ac5))
- *(activate)* Write entries.json before limine.conf and sync both - ([48345f7](https://github.com/laft-linux/laft/commit/48345f75895a0045150fbf0c2e88686adb2f63b3))
- *(activate)* Fail initramfs builds that lack required modules - ([3e16811](https://github.com/laft-linux/laft/commit/3e16811a5c9b18a732010a17d1dac5613bb49013))
- *(activate)* Fingerprint /etc, detect rewrites and version triggers - ([78af7de](https://github.com/laft-linux/laft/commit/78af7de22c79d87066be97cf71fd0fec74f6d8be))
- *(activate)* Make /etc resets keep backups and the live file - ([4772ed7](https://github.com/laft-linux/laft/commit/4772ed712551c53584f4e5874fceba42f7a132d5))
- *(activate)* Harden account ids, paths, records and write order - ([fb42f57](https://github.com/laft-linux/laft/commit/fb42f57394ede45e804d8bfde148207d69e940cb))
- *(activate)* Reject unknown LUKS options when reading the config - ([7a9ea28](https://github.com/laft-linux/laft/commit/7a9ea28eb539b1430083201a9b153dc097828988))
- *(boot)* Preserve the ESP when reconciling after a live cut - ([148f94a](https://github.com/laft-linux/laft/commit/148f94a26542ae2559addfc8c3657a542ca0c7ff))
- *(boot)* Read boot.json through one shared lenient definition - ([27a30a4](https://github.com/laft-linux/laft/commit/27a30a46a5baffb6d6aeeb2a2ab0db89c68026a6))
- *(config)* Give exhausted ids and unknown accounts their own codes - ([1052de8](https://github.com/laft-linux/laft/commit/1052de8bf6df8bac214aff04b2ce18b566fe6b66))
- *(config)* Point value errors at the setting they are about - ([2dd2357](https://github.com/laft-linux/laft/commit/2dd235706ffec994c39e273cff0d3da7123f438f))
- *(svc)* Write rendered entries through one shared writer - ([66c917b](https://github.com/laft-linux/laft/commit/66c917b330184a004c3a2cb071540a3efe69f1c7))

### 🚜 Refactor

- *(activate)* Reuse write_json and document internal panics - ([6d228ab](https://github.com/laft-linux/laft/commit/6d228abcf87114d236ed94af8dc421446a6a9db1))
- *(activate)* State index invariants and list the store once - ([d240813](https://github.com/laft-linux/laft/commit/d2408137fde32c45abeb5f08f6dc4f91a8c49203))
- *(svc)* Declare the standard services only in base.stav - ([9c41116](https://github.com/laft-linux/laft/commit/9c41116ea8102f995a28fabe9b47c4a8d3c5e83b))
- Stop dropping check failures and a dead fallback - ([afe875f](https://github.com/laft-linux/laft/commit/afe875f4b5dfc0d801061a28c2d4c3206ad6682b))

### 🧪 Testing

- *(activate)* Build the test generations with format 2 - ([5f7c909](https://github.com/laft-linux/laft/commit/5f7c909eda570ddc8724ae4296a1c8eb08c941fb))
- *(activate)* Check boot trials with the laft-boot decision - ([5118963](https://github.com/laft-linux/laft/commit/5118963988e383318d9f5e8b8d173e86ffd4a70c))
- *(activate)* Cover trigger failures, state records and cycles - ([d33c819](https://github.com/laft-linux/laft/commit/d33c819f6b868e61e12b65d4cf9ba5904b40a55d))
- *(vm)* Boot after interrupting ESP publication - ([879b015](https://github.com/laft-linux/laft/commit/879b0151e73103e8d3bd45533b8cbb764c6cc021))
- Write stand-in programs from a child process - ([f503eaf](https://github.com/laft-linux/laft/commit/f503eafe2ac748e9a51597c0f144d960caec8f48))
- Remove read-only test trees through a shared helper - ([747454a](https://github.com/laft-linux/laft/commit/747454a427b3207581b79e93b53904710ab58253))
