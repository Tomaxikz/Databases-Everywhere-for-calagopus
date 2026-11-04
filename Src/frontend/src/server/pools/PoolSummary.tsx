import { faHardDrive, faMemory, faMicrochip } from '@fortawesome/free-solid-svg-icons';
import { Stack, Text } from '@mantine/core';
import StatCard from '@/elements/data-display/StatCard.tsx';
import { bytesToString, mbToBytes } from '@/lib/format/size.ts';
import type { DbevSharedPool, PoolLimits, PoolResourceSample } from '../../api/types.ts';
import { poolMetricValue } from '../../components/poolMetrics.ts';
import translations from '../../translations.ts';

export default function PoolSummary({ pool, limits }: { pool: DbevSharedPool | null; limits?: PoolLimits }) {
  const { t } = translations.useTranslations();
  const unavailable = t('pools.unavailable', {});
  const cpuCores = pool ? pool.cpu.limit_cores : limits?.cpu_cores;
  const memoryLimit = pool ? pool.memory.limit_bytes : limits ? mbToBytes(limits.memory_mib) : undefined;
  const diskLimit = pool ? pool.disk.limit_bytes : limits ? mbToBytes(limits.disk_mib) : undefined;
  const cpu = pool ? poolMetricValue(pool.cpu.usage_percent, pool.cpu.sample) : null;
  const memory = pool ? poolMetricValue(pool.memory.usage_bytes, pool.memory.sample) : null;
  const disk = pool ? poolMetricValue(pool.disk.usage_bytes, pool.disk.sample) : null;
  const bytes = (value: number | null) => (value === null ? unavailable : bytesToString(value));
  const samples: [string, PoolResourceSample | undefined][] = [
    [t('pools.cpu', {}), pool?.cpu.sample],
    [t('pools.memory', {}), pool?.memory.sample],
    [t('pools.disk', {}), pool?.disk.sample],
  ];
  const problems = samples.flatMap(([label, sample]) =>
    sample?.diagnostic?.message ? [{ label, diagnostic: sample.diagnostic }] : [],
  );

  return (
    <Stack gap='xs'>
      <div className='grid min-w-0 grid-cols-1 gap-4 lg:grid-cols-3'>
        <StatCard
          icon={faMicrochip}
          label={t('pools.cpu', {})}
          value={cpu === null ? unavailable : `${Number(cpu.toFixed(2))}%`}
          limit={cpuCores === undefined ? null : `${Number((cpuCores * 100).toFixed(2))}%`}
          details={
            cpuCores === undefined
              ? null
              : cpuCores === 1
                ? t('poolWorkspace.oneCore', {})
                : t('poolWorkspace.cores', { cores: cpuCores })
          }
          progress={cpu}
          total={cpuCores === undefined ? null : cpuCores * 100}
        />
        <StatCard
          icon={faMemory}
          label={t('pools.memory', {})}
          value={bytes(memory)}
          limit={memoryLimit === undefined ? null : bytesToString(memoryLimit)}
          progress={memory}
          total={memoryLimit}
        />
        <StatCard
          icon={faHardDrive}
          label={t('pools.disk', {})}
          value={bytes(disk)}
          limit={diskLimit === undefined ? null : bytesToString(diskLimit)}
          details={pool ? t('admin.runtimeOverview.reserved', { size: bytesToString(pool.disk.reserved_bytes) }) : null}
          progress={disk}
          total={diskLimit}
        />
      </div>
      {problems.map(({ label, diagnostic }) => (
        <Text key={label} size='xs' c='yellow'>
          {label}: {diagnostic.message}
          {typeof diagnostic.error_id === 'string' && ` (${t('poolWorkspace.supportId', { id: diagnostic.error_id })})`}
        </Text>
      ))}
    </Stack>
  );
}
