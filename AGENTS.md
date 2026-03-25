# YSA guidelines

## Language design for ysa

The language should be simple with no unclear behavior.
The only exceptions are built-in functions these start with `@` and should be clearly documented.

## Rust and compiler

We want the compiler to be fully modular and extensible we focus on future proofing the language and compiler. We want to be able to add new features without breaking old code and without having to rewrite the entire compiler.

We never want to have legacy or backwards compatibility in the code. We are still version 0 so we can break the language and compiler as much as we want. We want to be able to iterate quickly and add new features without having to worry about breaking old code. Instead remove legacy and backwards code, focus on one clean implementation.

