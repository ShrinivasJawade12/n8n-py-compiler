# ADR-004: Distribution as a single native executable
Status: accepted. `cargo build --release` produces `n8n2py.exe`; the prebuilt React UI and the
Python runtime templates (`runtime_py/`) are embedded with `include_dir!`/`include_str!`.
Validating a generated project needs a Python 3.12 interpreter on the machine; if none is found,
or dependencies cannot be installed, the affected tests are reported as unverified, not passed.
