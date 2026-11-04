import { useQuery } from '@tanstack/react-query';
import { listDatabases } from '../../api/client.ts';
import type { DatabaseList, DatabaseRecord } from '../../api/types.ts';

export const databasesEverywhereQueryKey = (server: string) =>
  ['extensions', 'com.tomaxikz.databaseseverywhere', 'servers', server, 'databases'] as const;

export function serverHasDatabasesEverywhere(server: { featureLimits?: Record<string, unknown> } | undefined) {
  return (
    server?.featureLimits?.databasesEverywhereAvailable === true ||
    server?.featureLimits?.databasesEverywhereInUse === true
  );
}

export function withCreatedDatabase(current: DatabaseList | undefined, database: DatabaseRecord) {
  return current
    ? {
        ...current,
        database_usage: current.database_usage + 1,
        dedicated_database_usage: current.dedicated_database_usage + (database.deployment_mode === 'dedicated' ? 1 : 0),
        shared_database_usage: current.shared_database_usage + (database.deployment_mode === 'shared' ? 1 : 0),
        databases: [...current.databases, database],
      }
    : current;
}

export function useDatabasesEverywhere(server: string, enabled: boolean) {
  return useQuery({
    queryKey: databasesEverywhereQueryKey(server),
    queryFn: () => listDatabases(server),
    enabled: Boolean(server) && enabled,
    staleTime: 15_000,
    refetchOnWindowFocus: true,
  });
}
