import { isTauri } from "@tauri-apps/api/core";
import { HttpTransferClient } from "./httpClient";
import { mockClient } from "./mockClient";
import { TauriTransferClient } from "./client";
import type { TransferClient } from "./types";

const apiUrl = import.meta.env.VITE_QUANTAFLOW_API_URL as string | undefined;
const mode = import.meta.env.VITE_QUANTAFLOW_MODE as string | undefined;

class MissingBrowserServiceClient implements TransferClient {
  private unavailable(): never {
    throw new Error("No QuantaFlow API is configured. Set VITE_QUANTAFLOW_API_URL, or explicitly set VITE_QUANTAFLOW_MODE=mock for demo mode.");
  }
  async listProfiles() { return this.unavailable(); }
  async saveProfile() { return this.unavailable(); }
  async deleteProfile() { return this.unavailable(); }
  async setCredential() { return this.unavailable(); }
  async deleteCredential() { return this.unavailable(); }
  async discoverHosts() { return this.unavailable(); }
  async discoverPrivateKeys() { return this.unavailable(); }
  async listDirectory() { return this.unavailable(); }
  async listLocalDirectory() { return this.unavailable(); }
  async enqueueUpload() { return this.unavailable(); }
  async enqueueDownload(_profileId: string, _remotePath: string, _localPath?: string, _recursive?: boolean) { return this.unavailable(); }
  async listJobs() { return this.unavailable(); }
  async cancelJob() { return this.unavailable(); }
  async setConcurrency() { return this.unavailable(); }
}

export function createTransferClient(): TransferClient {
  if (isTauri()) return new TauriTransferClient();
  if (apiUrl) return new HttpTransferClient(apiUrl);
  if (mode === "mock") return mockClient;
  return new MissingBrowserServiceClient();
}
