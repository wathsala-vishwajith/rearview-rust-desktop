# Rearview

![Rearview demo](imgs/demo.png)

Rearview is a small desktop application that shows your camera feed in a window. On macOS, you can set the window to stay always on top from the Window menu.

## Requirements

Install Rust (edition 2024 or later) before you build the application.

## Build and Run

### macOS

```sh
cargo build --release
cargo run --release
```

### Linux

Install the required libraries:

```sh
sudo apt-get update
sudo apt-get install -y libclang-dev libv4l-dev pkg-config
```

Then build and run the application:

```sh
cargo build --release
cargo run --release
```

### Windows

```sh
cargo build --release
cargo run --release
```
