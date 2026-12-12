# An issue for gfx-rs/wgpu

Not posted. The version of `igvk64.dll` and the fault offset are from the
"Application Error" entry of Event Viewer on the Surface Go 3, with
`rusty6022-0.2.0-x86_64-windows.exe` started with `WGPU_BACKEND=vulkan`.

---

**Title:** Vulkan: access violation in igvk64.dll at device creation,
Intel Gen9 on Windows, driver 31.0.101.2135

### Description

On two machines with Intel Gen9 integrated graphics and Windows 11, a
program that uses wgpu through eframe exits without a window and without
an error when the Vulkan backend is used. The process dies with an access
violation in `igvk64.dll`, Intel's Vulkan driver, in or right after
`vkCreateDevice`. With the Direct3D 12 backend the same program works on
the same GPUs.

### Steps to reproduce

1. Take any eframe application with the wgpu renderer. Seen with
   [rusty6022](https://github.com/anarsoul/rusty6022) `v0.2.0-rc3`,
   started as `rusty6022.exe --virtual --log log.txt`, which needs no
   hardware.
2. Set `WGPU_BACKEND=vulkan` and `RUST_LOG=debug`. Without
   `WGPU_BACKEND` the result is the same, as wgpu takes the Vulkan
   adapter first.
3. Start the program.

### Expected

A window, or an error from `request_device` that the program can handle,
for example by trying another adapter.

### Observed

- No window. The process exits about 1 ms after the last line of the
  log, which is `Supported extensions: ...` of
  `wgpu_hal::vulkan::adapter`, written just before `vkCreateDevice`.
- The exit code is -1073741819 (0xC0000005, access violation).
- Event Viewer, "Application Error": the faulting module is `igvk64.dll`,
  version 31.0.101.2135, time stamp 0x67c9af60, exception code
  0xc0000005, fault offset 0x000000000064ea72. The module is
  `C:\Windows\System32\DriverStore\FileRepository\iigd_dch.inf_amd64_455c6697b7aa9522\igvk64.dll`.
- There is no Rust panic: the panic hook does not run.
- With `WGPU_BACKEND=vulkan` no Gl or Dx12 instance exists in the
  process, so an interaction with Intel's OpenGL or Direct3D driver is
  ruled out.
- With `WGPU_BACKEND=dx12` the same GPU creates its device and renders,
  with no warning in the log.
- `WGPU_BACKEND=gl` was not tried.

### Platform

- wgpu 30.0.2 (wgpu-hal 30.0.2), through eframe and egui-wgpu 0.38.0.
- Windows 11, build 26100 on the second machine.
- ThinkPad T480, Intel UHD Graphics 620.
- Surface Go 3, Intel UHD Graphics 615 (`8086:591C`).
- Intel graphics driver 31.0.101.2135 on both. This is the legacy branch
  for 6th to 10th generation processors, so a newer driver is not to be
  expected.

### Notes

Which extension or feature triggers the crash was not determined. #4599
may be related: there `VK_EXT_robustness2`, which wgpu enables when the
driver advertises it, broke rendering on an older Intel driver on
Windows. This is a guess by analogy; it was not tested here.

The full debug log up to the crash, with the list of supported
extensions, can be attached.
