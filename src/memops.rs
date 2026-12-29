//! Freestanding SysV x86-64 memory primitives emitted by LLVM.
use core::arch::global_asm;

global_asm!(include_str!("memops.S"));
