/** Typed convenience wrapper over any `WrenTransport`. */
import type {
  Action,
  ComboDef,
  Component,
  Components,
  DeviceInfo,
  DisplaySettings,
  DonglePower,
  HoldTapProfile,
  LinkDiagnostics,
  DeviceStatus,
  OutputMode,
  PowerPolicy,
  ReconnectDiagnostics,
  RpcError,
  RpcRequest,
  RpcResponse,
  RpcResponseKind,
} from "../protocol";
import type { WrenTransport } from "./types";

export class RpcRemoteError extends Error {
  constructor(
    readonly error: RpcError,
    readonly request: RpcRequest["kind"],
  ) {
    super(`${request} failed: ${error}`);
    this.name = "RpcRemoteError";
  }
}

export class UnexpectedResponseError extends Error {
  constructor(expected: string, got: string) {
    super(`expected ${expected} response, got ${got}`);
    this.name = "UnexpectedResponseError";
  }
}

type ResponseOf<K extends RpcResponseKind> = Extract<RpcResponse, { kind: K }>;

export class WrenClient {
  private legacyStatus = false;

  constructor(readonly transport: WrenTransport) {}

  async call<K extends RpcResponseKind>(req: RpcRequest, expect: K): Promise<ResponseOf<K>> {
    const res = await this.transport.request(req);
    if (res.kind === "Error") throw new RpcRemoteError(res.error, req.kind);
    if (res.kind !== expect) throw new UnexpectedResponseError(expect, res.kind);
    return res as ResponseOf<K>;
  }

  async ping(value: number): Promise<number> {
    return (await this.call({ kind: "Ping", value }, "Pong")).value;
  }
  async deviceInfo(): Promise<DeviceInfo> {
    return (await this.call({ kind: "GetDeviceInfo" }, "DeviceInfo")).info;
  }
  async status(): Promise<DeviceStatus> {
    if (!this.legacyStatus) {
      const res = await this.transport.request({ kind: "GetStatusWithBattery" });
      if (res.kind === "StatusWithBattery") return res.status;
      if (res.kind !== "Error") throw new UnexpectedResponseError("StatusWithBattery", res.kind);
      if (res.error !== "CodecError" && res.error !== "Unsupported") throw new RpcRemoteError(res.error, "GetStatusWithBattery");
      // One probe per connection, not a failed request on every poll.
      this.legacyStatus = true;
    }
    return (await this.call({ kind: "GetStatus" }, "Status")).status;
  }
  async layer(layer: number): Promise<Action[]> {
    return (await this.call({ kind: "GetLayer", layer }, "Layer")).keys;
  }
  async setKey(layer: number, key_index: number, action: Action): Promise<void> {
    await this.call({ kind: "SetKey", layer, key_index, action }, "Ok");
  }
  async holdTapProfile(id: number): Promise<HoldTapProfile> {
    return (await this.call({ kind: "GetHoldTapProfile", id }, "HoldTapProfile")).profile;
  }
  async setHoldTapProfile(profile: HoldTapProfile): Promise<void> {
    await this.call({ kind: "SetHoldTapProfile", profile }, "Ok");
  }
  async combo(id: number): Promise<ComboDef> {
    return (await this.call({ kind: "GetCombo", id }, "Combo")).combo;
  }
  async setCombo(combo: ComboDef): Promise<void> {
    await this.call({ kind: "SetCombo", combo }, "Ok");
  }
  async donglePower(): Promise<DonglePower> {
    return (await this.call({ kind: "GetDonglePower" }, "DonglePower")).policy;
  }
  async setDonglePower(policy: DonglePower): Promise<void> {
    await this.call({ kind: "SetDonglePower", policy }, "Ok");
  }
  async powerPolicy(): Promise<PowerPolicy> {
    return (await this.call({ kind: "GetPowerPolicy" }, "PowerPolicy")).policy;
  }
  async setPowerPolicy(policy: PowerPolicy): Promise<void> {
    await this.call({ kind: "SetPowerPolicy", policy }, "Ok");
  }
  async saveConfig(): Promise<void> {
    await this.call({ kind: "SaveConfig" }, "Ok");
  }
  async display(): Promise<ResponseOf<"Display">> {
    return this.call({ kind: "GetDisplay" }, "Display");
  }
  async setDisplay(settings: DisplaySettings): Promise<void> {
    await this.call({ kind: "SetDisplay", settings }, "Ok");
  }
  async resetDefaults(): Promise<void> {
    await this.call({ kind: "ResetDefaults" }, "Ok");
  }
  async setOutputMode(mode: OutputMode): Promise<void> {
    await this.call({ kind: "SetOutputMode", mode }, "Ok");
  }
  async components(): Promise<Components> {
    return (await this.call({ kind: "GetComponents" }, "Components")).components;
  }
  async enterBootloader(component: Component): Promise<void> {
    await this.call({ kind: "EnterBootloader", component }, "Ok");
  }

  /**
   * Snapshot of link, queue and power diagnostics, or `null` when the firmware
   * predates the RPC: older builds cannot decode request discriminant 15 and
   * answer `Error(CodecError)`; builds without a diagnostics source answer
   * `Error(Unsupported)`. Neither is a fault, so neither throws.
   */
  async getDiagnostics(): Promise<LinkDiagnostics | null> {
    const res = await this.transport.request({ kind: "GetDiagnostics" });
    if (res.kind === "Diagnostics") return res.diagnostics;
    if (res.kind !== "Error") throw new UnexpectedResponseError("Diagnostics", res.kind);
    if (res.error === "CodecError" || res.error === "Unsupported") return null;
    throw new RpcRemoteError(res.error, "GetDiagnostics");
  }

  /**
   * How fast this boot reached a host, or `null` when the firmware predates
   * request discriminant 16 (`Error(CodecError)`) or has no host radio
   * (`Error(Unsupported)`).
   */
  async getReconnectDiagnostics(): Promise<ReconnectDiagnostics | null> {
    const res = await this.transport.request({ kind: "GetReconnectDiagnostics" });
    if (res.kind === "ReconnectDiagnostics") return res.reconnect;
    if (res.kind !== "Error") throw new UnexpectedResponseError("ReconnectDiagnostics", res.kind);
    if (res.error === "CodecError" || res.error === "Unsupported") return null;
    throw new RpcRemoteError(res.error, "GetReconnectDiagnostics");
  }
}
