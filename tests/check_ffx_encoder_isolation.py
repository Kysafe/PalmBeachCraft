"""Source regression guard; not a substitute for Windows Vulkan runtime testing.

Run: python3 tests/check_ffx_encoder_isolation.py
"""
from pathlib import Path
import re

source = (Path(__file__).resolve().parents[1] / "src/render_engine/ffx_vk.rs").read_text()
start = source.index("            let mut ffx_encoder =")
end = source.index("            dispatch_ok\n", start)
block = source[start:end]
# Only raw encoding and finalization may be performed on this encoder.
methods = re.findall(r"\bffx_encoder\s*\.\s*(\w+)", block)
assert methods == ["as_hal_mut", "finish"], methods
assert "&mut ffx_encoder" not in block, "Encoder passed to a wgpu helper"
assert "time_span(" not in block, "Diagnostic span added to raw encoder"
assert re.search(r"if dispatch_ok\s*\{\s*render_context.add_command_buffer", block)
assert "diagnostic::RecordDiagnostics" not in source
print("PASS: SDK encoder remains raw-only; failed buffers are not submitted")
