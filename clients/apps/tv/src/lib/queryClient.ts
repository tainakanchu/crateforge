// TV アプリ全体で 1 つの React Query クライアント（永続化なし）。
// サーバー切替時に消すため（lib/serverScope.ts）、ルートレイアウトから切り出している。

import { QueryClient } from "@tanstack/react-query";

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 5 * 60 * 1000, // 5分は再取得しない
      gcTime: 30 * 60 * 1000, // 30分メモリ保持
      retry: 1,
    },
  },
});
