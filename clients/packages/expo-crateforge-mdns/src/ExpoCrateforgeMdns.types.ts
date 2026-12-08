/**
 * A Crateforge server discovered on the local network via mDNS.
 *
 * - `name`: the mDNS service instance name (e.g. "Crateforge").
 * - `host`: the resolved IP address (IPv4) the server is reachable at.
 * - `port`: the TCP port the HTTP API is bound to.
 * - `serverId`: the server's persistent ID, read from the mDNS TXT record `id`
 *   (same value as `/api/health` `serverId`). Absent when the server is older / does not advertise it.
 * - `serverName`: the user-facing server name, from the TXT record `name`. Absent when not advertised.
 */
export type DiscoveredService = {
  name: string;
  host: string;
  port: number;
  serverId?: string;
  serverName?: string;
};
