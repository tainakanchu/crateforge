// mDNS 探索の共有と接続ストアへの受け渡し（#92）のテスト。
/* eslint-disable import/first -- jest.mock の後に import する（モック対象を先に差し替えるため） */

const mockFound = new Set<(svc: unknown) => void>();
const mockLost = new Set<(p: { name: string }) => void>();
const mockStart = jest.fn();
const mockStop = jest.fn();

jest.mock("expo-crateforge-mdns", () => ({
  isAvailable: () => true,
  startDiscovery: (...a: unknown[]) => mockStart(...a),
  stopDiscovery: () => mockStop(),
  addServiceFoundListener: (l: (svc: unknown) => void) => {
    mockFound.add(l);
    return { remove: () => mockFound.delete(l) };
  },
  addServiceLostListener: (l: (p: { name: string }) => void) => {
    mockLost.add(l);
    return { remove: () => mockLost.delete(l) };
  },
}));

import { useConnection } from "@crateforge/core";

import { acquireDiscovery, currentDiscovered, discoverForAWhile, resetDiscovery } from "@/lib/mdnsDiscovery";

const found = (svc: object) => mockFound.forEach((l) => l(svc));
const lost = (name: string) => mockLost.forEach((l) => l({ name }));

let report: jest.SpyInstance;

beforeEach(() => {
  resetDiscovery();
  mockFound.clear();
  mockLost.clear();
  mockStart.mockClear();
  mockStop.mockClear();
  report = jest.spyOn(useConnection.getState(), "reportDiscovered").mockImplementation(() => {});
});

afterEach(() => {
  report.mockRestore();
  jest.useRealTimers();
});

it("見つかったサービスを reportDiscovered に渡す（TXT の serverId / serverName ごと）", () => {
  const release = acquireDiscovery();
  expect(mockStart).toHaveBeenCalledTimes(1);
  const svc = { name: "Home", host: "10.0.0.1", port: 8787, serverId: "AAAAAAAAAAAAAAAA", serverName: "母艦" };
  found(svc);
  expect(report).toHaveBeenLastCalledWith([svc]);
  // 同じ host:port は重ねない。
  found(svc);
  expect(currentDiscovered()).toHaveLength(1);
  // 消えたら一覧からも外す。
  lost("Home");
  expect(report).toHaveBeenLastCalledWith([]);
  release();
  expect(mockStop).toHaveBeenCalledTimes(1);
});

it("参照カウント: 最後の解除で止める（片方の画面を閉じても止まらない）", () => {
  const a = acquireDiscovery();
  const b = acquireDiscovery();
  expect(mockStart).toHaveBeenCalledTimes(1);
  a();
  a();
  expect(mockStop).not.toHaveBeenCalled();
  b();
  expect(mockStop).toHaveBeenCalledTimes(1);
});

it("起動直後の探索は時間が来たら止まる", () => {
  jest.useFakeTimers();
  discoverForAWhile(1000);
  expect(mockStart).toHaveBeenCalledTimes(1);
  jest.advanceTimersByTime(1000);
  expect(mockStop).toHaveBeenCalledTimes(1);
});
