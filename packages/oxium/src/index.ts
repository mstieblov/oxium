import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const PKG_DIR = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export interface NativeNodeSessionBinding {
  readonly deviceId: string;
  readonly proxyUrl: string;
  actJson(
    selectorJson: string,
    actionJson: string,
    timeoutMs?: number,
  ): Promise<string>;
  expectNetworkJson(expectationJson: string, timeoutMs?: number): Promise<void>;
  screenshot(savePath?: string): Promise<Buffer>;
  registerStubJson(mappingJson: string): string;
  loadWiremockDir(dirPath: string): number;
  stubCallCount(stubId: string): number;
  capturedExchangesJson(): string;
  registerWsChannel(urlPath: string, host?: string): string;
  wsPushText(channelId: string, text: string): void;
  wsAddAutoReply(
    channelId: string,
    matchSubstring: string,
    replyPayload: string,
  ): void;
  wsClose(channelId: string): void;
  capturedWsFramesJson(): string;
  setNetworkMode(mode: NetworkMode): void;
  resetTestScope(): void;
  addPassthroughHost(hostPattern: string): void;
  installApp(appPath: string): Promise<void>;
  launchApp(appId?: string): Promise<void>;
  terminateApp(appId?: string): Promise<void>;
  clearAppState(appId?: string): Promise<void>;
  openDeepLink(url: string): Promise<void>;
  beginTest(testName: string): void;
  finishTest(passed: boolean, failureMessage?: string): Promise<string | null>;
  flushSuiteReports(): string[];
  startRecording(): Promise<void>;
  simulateVirtualTap(x: number, y: number): Promise<void>;
  stopAndGenerateRecording(testName: string): Promise<string>;
}

interface NativeAddonModule {
  NativeNodeSession: {
    connect(
      target?: string,
      configPath?: string,
      serialOrAddr?: string,
      reportDir?: string,
    ): Promise<NativeNodeSessionBinding>;
  };
}

function platformAddonFilename(): string {
  const { platform, arch } = process;
  if (platform === "linux") {
    return `oxium.linux-${arch}-gnu.node`;
  }
  if (platform === "darwin") {
    return `oxium.darwin-${arch}.node`;
  }
  if (platform === "win32") {
    return `oxium.win32-${arch}-msvc.node`;
  }
  return `oxium.${platform}-${arch}.node`;
}

function loadNativeAddon(): NativeAddonModule {
  const envOverride = process.env.OXIUM_NODE_ADDON_PATH;
  const platformFile = platformAddonFilename();
  const candidates = [
    ...(envOverride ? [resolve(envOverride)] : []),
    resolve(PKG_DIR, "native", platformFile),
    resolve(PKG_DIR, "oxium.node"),
    resolve(PKG_DIR, "../../target/release/oxium.node"),
    resolve(PKG_DIR, "../../target/debug/oxium.node"),
  ];
  for (const candidate of candidates) {
    if (existsSync(candidate)) {
      return require(candidate) as NativeAddonModule;
    }
  }
  throw new Error(
    `Oxium native addon (${platformFile}) not found for ${process.platform}/${process.arch}. ` +
      `If installing from source, build crates/oxium-node first or set OXIUM_NODE_ADDON_PATH ` +
      `(checked: ${candidates.join(", ")})`,
  );
}

export type TargetKind = "virtual" | "android" | "ios";
export type NetworkMode = "passthrough" | "hybrid" | "hermetic";

export interface ConnectOptions {
  target?: TargetKind;
  configPath?: string;
  device?: string;
  reportDir?: string;
}

export interface ActionResponse {
  ok: boolean;
  settled_frames: number;
  elapsed_ms: number;
  matched_bounds?: { x: number; y: number; w: number; h: number } | null;
  matched_text?: string | null;
  diagnostic?: string | null;
}

export interface ActionOptions {
  timeoutMs?: number;
}

export interface TypeTextOptions extends ActionOptions {
  clearFirst?: boolean;
}

export interface ScrollUntilVisibleOptions extends ActionOptions {
  maxSwipes?: number;
  dx?: number;
  dy?: number;
  durationMs?: number;
}

export class ElementLocator {
  /** @internal */
  public readonly _session: NativeNodeSessionBinding;
  /** @internal */
  public readonly _selector: Record<string, unknown>;

  constructor(
    session: NativeNodeSessionBinding,
    selector: Record<string, unknown>,
  ) {
    this._session = session;
    this._selector = selector;
  }

  async tap(opts?: ActionOptions): Promise<ActionResponse> {
    return this._act({ op: "tap" }, opts?.timeoutMs);
  }

  async doubleTap(opts?: ActionOptions): Promise<ActionResponse> {
    return this._act({ op: "double_tap" }, opts?.timeoutMs);
  }

  async scrollUntilVisible(
    opts?: ScrollUntilVisibleOptions,
  ): Promise<ActionResponse> {
    return this._act(
      {
        op: "scroll_until_visible",
        max_swipes: opts?.maxSwipes ?? 5,
        dx: opts?.dx ?? 0,
        dy: opts?.dy ?? -500,
        duration_ms: opts?.durationMs ?? 250,
      },
      opts?.timeoutMs,
    );
  }

  async focusWithDpad(
    key = "dpad_down",
    opts?: { maxSteps?: number; timeoutMs?: number },
  ): Promise<ActionResponse> {
    return this._act(
      {
        op: "focus_with_dpad",
        key,
        max_steps: opts?.maxSteps ?? 15,
      },
      opts?.timeoutMs,
    );
  }

  async longPress(
    durationMs = 600,
    opts?: ActionOptions,
  ): Promise<ActionResponse> {
    return this._act(
      { op: "long_press", duration_ms: durationMs },
      opts?.timeoutMs,
    );
  }

  async typeText(text: string, opts?: TypeTextOptions): Promise<ActionResponse> {
    return this._act(
      {
        op: "type_text",
        text,
        clear_first: opts?.clearFirst ?? true,
      },
      opts?.timeoutMs,
    );
  }

  async clearText(opts?: ActionOptions): Promise<ActionResponse> {
    return this._act({ op: "clear_text" }, opts?.timeoutMs);
  }

  async swipe(
    dx: number,
    dy: number,
    durationMs = 250,
    opts?: ActionOptions,
  ): Promise<ActionResponse> {
    return this._act(
      { op: "swipe", dx, dy, duration_ms: durationMs },
      opts?.timeoutMs,
    );
  }

  /** @internal */
  async _act(
    action: Record<string, unknown>,
    timeoutMs?: number,
  ): Promise<ActionResponse> {
    const raw = await this._session.actJson(
      JSON.stringify(this._selector),
      JSON.stringify(action),
      timeoutMs,
    );
    return JSON.parse(raw) as ActionResponse;
  }
}

export class AppDriver {
  /** @internal */
  public readonly _session: NativeNodeSessionBinding;

  constructor(session: NativeNodeSessionBinding) {
    this._session = session;
  }

  get deviceId(): string {
    return this._session.deviceId;
  }

  async screenshot(savePath?: string): Promise<Buffer> {
    return this._session.screenshot(savePath);
  }

  async install(appPath: string): Promise<void> {
    await this._session.installApp(appPath);
  }

  async launch(appId?: string): Promise<void> {
    await this._session.launchApp(appId);
  }

  async terminate(appId?: string): Promise<void> {
    await this._session.terminateApp(appId);
  }

  async clearState(appId?: string): Promise<void> {
    await this._session.clearAppState(appId);
  }

  async openDeepLink(url: string): Promise<void> {
    await this._session.openDeepLink(url);
  }

  async pressBack(opts?: ActionOptions): Promise<ActionResponse> {
    const raw = await this._session.actJson(
      JSON.stringify({ kind: "test_id", value: "__system_back__" }),
      JSON.stringify({ op: "press_back" }),
      opts?.timeoutMs,
    );
    return JSON.parse(raw) as ActionResponse;
  }

  async pressKey(
    key: string,
    opts?: ActionOptions & { durationMs?: number },
  ): Promise<ActionResponse> {
    const payload: Record<string, unknown> = { op: "press_key", key };
    if (opts?.durationMs !== undefined) {
      payload.duration_ms = opts.durationMs;
    }
    const raw = await this._session.actJson(
      JSON.stringify({ kind: "test_id", value: "__device_key__" }),
      JSON.stringify(payload),
      opts?.timeoutMs,
    );
    return JSON.parse(raw) as ActionResponse;
  }

  async wakeUp(opts?: ActionOptions): Promise<ActionResponse> {
    return this.pressKey("wakeup", opts);
  }

  /**
   * Injects a Wear OS rotary crown/bezel scroll using Android `AXIS_SCROLL` polarity
   * (`delta > 0` scrolls up / toward top, `< 0` scrolls down / toward bottom).
   */
  async rotaryScroll(
    delta: number,
    opts?: ActionOptions,
  ): Promise<ActionResponse> {
    const raw = await this._session.actJson(
      JSON.stringify({ kind: "test_id", value: "__rotary_scroll__" }),
      JSON.stringify({ op: "rotary_scroll", delta }),
      opts?.timeoutMs,
    );
    return JSON.parse(raw) as ActionResponse;
  }

  id(testId: string): ElementLocator {
    return new ElementLocator(this._session, {
      kind: "test_id",
      value: testId,
    });
  }

  text(exactText: string): ElementLocator {
    return new ElementLocator(this._session, {
      kind: "text",
      value: exactText,
    });
  }

  textContains(substring: string): ElementLocator {
    return new ElementLocator(this._session, {
      kind: "text_contains",
      value: substring,
    });
  }

  label(accessibilityLabel: string): ElementLocator {
    return new ElementLocator(this._session, {
      kind: "label",
      value: accessibilityLabel,
    });
  }

  placeholder(hintText: string): ElementLocator {
    return new ElementLocator(this._session, {
      kind: "placeholder",
      value: hintText,
    });
  }

  role(roleName: string, opts?: { text?: string }): ElementLocator {
    const base: Record<string, unknown> = {
      kind: "role",
      value: roleName.toLowerCase(),
    };
    if (opts?.text !== undefined) {
      return new ElementLocator(this._session, {
        kind: "all",
        value: [base, { kind: "text", value: opts.text }],
      });
    }
    return new ElementLocator(this._session, base);
  }
}

export class StubHandle {
  /** @internal */
  public readonly _session: NativeNodeSessionBinding;
  public readonly stubId: string;

  constructor(session: NativeNodeSessionBinding, stubId: string) {
    this._session = session;
    this.stubId = stubId;
  }

  get callCount(): number {
    return this._session.stubCallCount(this.stubId);
  }
}

export interface StubResponseStep {
  status?: number;
  jsonBody?: unknown;
  body?: string;
  headers?: Record<string, string>;
  delayMs?: number;
}

export class StubBuilder {
  private readonly session: NativeNodeSessionBinding;
  private readonly method: string;
  private readonly urlPath: string;
  private readonly host?: string;
  private readonly steps: Record<string, unknown>[] = [];

  constructor(
    session: NativeNodeSessionBinding,
    method: string,
    urlPath: string,
    host?: string,
  ) {
    this.session = session;
    this.method = method;
    this.urlPath = urlPath;
    this.host = host;
  }

  thenRespond(status = 200, opts?: Omit<StubResponseStep, "status">): this {
    const step: Record<string, unknown> = {
      status,
      headers: opts?.headers ?? {},
      fixedDelayMilliseconds: opts?.delayMs ?? 0,
    };
    if (opts?.jsonBody !== undefined) {
      step.jsonBody = opts.jsonBody;
    } else if (opts?.body !== undefined) {
      step.body = opts.body;
    }
    this.steps.push(step);
    return this;
  }

  register(): StubHandle {
    if (this.steps.length === 0) {
      this.thenRespond(200, { jsonBody: {} });
    }
    const requestPat: Record<string, unknown> = {
      method: this.method.toUpperCase(),
      urlPath: this.urlPath,
    };
    if (this.host) {
      requestPat.host = this.host;
    }
    const mapping: Record<string, unknown> = {
      priority: 1,
      request: requestPat,
      response: this.steps[0],
    };
    if (this.steps.length > 1) {
      mapping.responseSequence = this.steps;
    }
    const id = this.session.registerStubJson(JSON.stringify(mapping));
    return new StubHandle(this.session, id);
  }
}

export interface CapturedExchange {
  started_mono_ms: number;
  duration_ms: number;
  method: string;
  scheme: string;
  host: string;
  path_and_query: string;
  request_headers: Record<string, string>;
  request_body: string;
  response_status: number;
  response_headers: Record<string, string>;
  response_body: string;
  matched_stub_id?: string | null;
}

export interface CapturedWsFrame {
  mono_ms: number;
  channel_id?: string | null;
  scheme: string;
  host: string;
  path_and_query: string;
  direction: "client_to_server" | "server_to_client";
  payload_text: string;
  is_binary: boolean;
}

export class WsChannelHandle {
  /** @internal */
  public readonly _session: NativeNodeSessionBinding;
  public readonly channelId: string;
  public readonly urlPath: string;

  constructor(
    session: NativeNodeSessionBinding,
    channelId: string,
    urlPath: string,
  ) {
    this._session = session;
    this.channelId = channelId;
    this.urlPath = urlPath;
  }

  pushText(text: string): void {
    this._session.wsPushText(this.channelId, text);
  }

  pushJson(payload: unknown): void {
    this._session.wsPushText(this.channelId, JSON.stringify(payload));
  }

  autoReply(whenContains: string, replyPayload: string | unknown): this {
    const rendered =
      typeof replyPayload === "string"
        ? replyPayload
        : JSON.stringify(replyPayload);
    this._session.wsAddAutoReply(this.channelId, whenContains, rendered);
    return this;
  }

  close(): void {
    this._session.wsClose(this.channelId);
  }
}

export class NetworkController {
  /** @internal */
  public readonly _session: NativeNodeSessionBinding;

  constructor(session: NativeNodeSessionBinding) {
    this._session = session;
  }

  get proxyUrl(): string {
    return this._session.proxyUrl;
  }

  setMode(mode: NetworkMode): void {
    this._session.setNetworkMode(mode);
  }

  addPassthroughHost(hostPattern: string): void {
    this._session.addPassthroughHost(hostPattern);
  }

  loadWiremockDir(dirPath: string): number {
    return this._session.loadWiremockDir(dirPath);
  }

  stub(
    method: string,
    urlPath: string,
    opts?: StubResponseStep & { host?: string },
  ): StubHandle {
    return new StubBuilder(this._session, method, urlPath, opts?.host)
      .thenRespond(opts?.status ?? 200, opts)
      .register();
  }

  sequence(
    method: string,
    urlPath: string,
    opts?: { host?: string },
  ): StubBuilder {
    return new StubBuilder(this._session, method, urlPath, opts?.host);
  }

  exchanges(): CapturedExchange[] {
    return JSON.parse(
      this._session.capturedExchangesJson(),
    ) as CapturedExchange[];
  }

  ws(urlPath: string, opts?: { host?: string }): WsChannelHandle {
    const id = this._session.registerWsChannel(urlPath, opts?.host);
    return new WsChannelHandle(this._session, id, urlPath);
  }

  wsFrames(): CapturedWsFrame[] {
    return JSON.parse(
      this._session.capturedWsFramesJson(),
    ) as CapturedWsFrame[];
  }
}

export class LocatorAssertions {
  private readonly locator: ElementLocator;
  private readonly timeoutMs?: number;

  constructor(locator: ElementLocator, timeoutMs?: number) {
    this.locator = locator;
    this.timeoutMs = timeoutMs;
  }

  async toBeVisible(): Promise<ActionResponse> {
    return this.check({ condition: "to_be_visible" });
  }

  async notToBeVisible(): Promise<ActionResponse> {
    return this.check({ condition: "not_to_be_visible" });
  }

  async toBeEnabled(): Promise<ActionResponse> {
    return this.check({ condition: "to_be_enabled" });
  }

  async toBeDisabled(): Promise<ActionResponse> {
    return this.check({ condition: "to_be_disabled" });
  }

  async toBeChecked(): Promise<ActionResponse> {
    return this.check({ condition: "to_be_checked" });
  }

  async notToBeChecked(): Promise<ActionResponse> {
    return this.check({ condition: "not_to_be_checked" });
  }

  async toBeFocused(): Promise<ActionResponse> {
    return this.check({ condition: "to_be_focused" });
  }

  async toHaveText(expected: string): Promise<ActionResponse> {
    return this.check({ condition: "to_have_text", expected });
  }

  async toContainText(substring: string): Promise<ActionResponse> {
    return this.check({ condition: "to_contain_text", substring });
  }

  async toMatchText(pattern: string | RegExp): Promise<ActionResponse> {
    const source = typeof pattern === "string" ? pattern : pattern.source;
    return this.check({ condition: "to_match_text", pattern: source });
  }

  async toHaveCount(count: number): Promise<ActionResponse> {
    return this.check({ condition: "to_have_count", count });
  }

  private async check(
    payload: Record<string, unknown>,
  ): Promise<ActionResponse> {
    return this.locator._act({ op: "expect", ...payload }, this.timeoutMs);
  }
}

export class StubAssertions {
  private readonly stub: StubHandle;
  private readonly timeoutMs?: number;

  constructor(stub: StubHandle, timeoutMs?: number) {
    this.stub = stub;
    this.timeoutMs = timeoutMs;
  }

  async toHaveBeenCalled(opts?: {
    times?: number;
    minTimes?: number;
  }): Promise<void> {
    await this.stub._session.expectNetworkJson(
      JSON.stringify({
        kind: "stub_called",
        stub_id: this.stub.stubId,
        times: opts?.times ?? null,
        min_times: opts?.minTimes ?? null,
      }),
      this.timeoutMs,
    );
  }
}

export class NetworkAssertions {
  private readonly net: NetworkController;
  private readonly timeoutMs?: number;

  constructor(net: NetworkController, timeoutMs?: number) {
    this.net = net;
    this.timeoutMs = timeoutMs;
  }

  async toHaveCalled(
    method: string,
    urlPath: string,
    opts?: { times?: number; status?: number },
  ): Promise<void> {
    await this.net._session.expectNetworkJson(
      JSON.stringify({
        kind: "endpoint_called",
        method: method.toUpperCase(),
        url_path: urlPath,
        times: opts?.times ?? null,
        status: opts?.status ?? null,
      }),
      this.timeoutMs,
    );
  }

  async toHaveNoUnmockedRequests(): Promise<void> {
    await this.net._session.expectNetworkJson(
      JSON.stringify({ kind: "no_unmocked_requests" }),
      this.timeoutMs,
    );
  }
}

export class WsAssertions {
  private readonly ws: WsChannelHandle;
  private readonly timeoutMs?: number;

  constructor(ws: WsChannelHandle, timeoutMs?: number) {
    this.ws = ws;
    this.timeoutMs = timeoutMs;
  }

  async toBeConnected(opts?: { minConnections?: number }): Promise<void> {
    await this.ws._session.expectNetworkJson(
      JSON.stringify({
        kind: "ws_connected",
        channel_id: this.ws.channelId,
        min_connections: opts?.minConnections ?? 1,
      }),
      this.timeoutMs,
    );
  }

  async toHaveReceivedText(opts: {
    exact?: string;
    contains?: string;
    times?: number;
  }): Promise<void> {
    await this.ws._session.expectNetworkJson(
      JSON.stringify({
        kind: "ws_received_text",
        channel_id: this.ws.channelId,
        exact: opts.exact ?? null,
        contains: opts.contains ?? null,
        times: opts.times ?? null,
      }),
      this.timeoutMs,
    );
  }

  async toHaveReceivedJson(expected: unknown): Promise<void> {
    await this.ws._session.expectNetworkJson(
      JSON.stringify({
        kind: "ws_received_json",
        channel_id: this.ws.channelId,
        expected,
      }),
      this.timeoutMs,
    );
  }

  async toBeClosed(): Promise<void> {
    await this.ws._session.expectNetworkJson(
      JSON.stringify({
        kind: "ws_closed",
        channel_id: this.ws.channelId,
      }),
      this.timeoutMs,
    );
  }
}

export function expect(
  target: ElementLocator,
  opts?: ActionOptions,
): LocatorAssertions;
export function expect(
  target: StubHandle,
  opts?: ActionOptions,
): StubAssertions;
export function expect(
  target: WsChannelHandle,
  opts?: ActionOptions,
): WsAssertions;
export function expect(
  target: NetworkController,
  opts?: ActionOptions,
): NetworkAssertions;
export function expect(
  target: ElementLocator | StubHandle | WsChannelHandle | NetworkController,
  opts?: ActionOptions,
): LocatorAssertions | StubAssertions | WsAssertions | NetworkAssertions {
  if (target instanceof ElementLocator) {
    return new LocatorAssertions(target, opts?.timeoutMs);
  }
  if (target instanceof StubHandle) {
    return new StubAssertions(target, opts?.timeoutMs);
  }
  if (target instanceof WsChannelHandle) {
    return new WsAssertions(target, opts?.timeoutMs);
  }
  if (target instanceof NetworkController) {
    return new NetworkAssertions(target, opts?.timeoutMs);
  }
  throw new TypeError(
    "Unsupported expect() target: expected ElementLocator, StubHandle, WsChannelHandle, or NetworkController",
  );
}

export interface OxiumContext {
  app: AppDriver;
  net: NetworkController;
  session: NativeNodeSessionBinding;
  runTracedTest: <T>(
    testName: string,
    fn: (ctx: { app: AppDriver; net: NetworkController }) => Promise<T>,
  ) => Promise<T>;
}

export async function connect(opts?: ConnectOptions): Promise<OxiumContext> {
  const addon = loadNativeAddon();
  const session = await addon.NativeNodeSession.connect(
    opts?.target,
    opts?.configPath,
    opts?.device,
    opts?.reportDir,
  );
  const app = new AppDriver(session);
  const net = new NetworkController(session);

  const runTracedTest = async <T>(
    testName: string,
    fn: (ctx: { app: AppDriver; net: NetworkController }) => Promise<T>,
  ): Promise<T> => {
    session.beginTest(testName);
    try {
      const result = await fn({ app, net });
      await session.finishTest(true);
      session.resetTestScope();
      return result;
    } catch (err) {
      const msg = err instanceof Error ? (err.stack ?? err.message) : String(err);
      await session.finishTest(false, msg);
      session.resetTestScope();
      throw err;
    }
  };

  return { app, net, session, runTracedTest };
}
