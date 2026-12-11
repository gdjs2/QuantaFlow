/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly TAURI_ENV_PLATFORM?: "darwin" | "macos" | "windows" | "linux";
}
