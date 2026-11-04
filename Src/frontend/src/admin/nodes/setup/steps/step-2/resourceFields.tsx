import type { FieldDef } from '@/elements/form-engine/index.ts';
import Text from '@/elements/typography/Text.tsx';
import translations from '../../../../../translations.ts';
import type { NodeFormValues } from '../../../form/nodeForm.ts';

export function resourceFields(): FieldDef<NodeFormValues>[] {
  const { t } = translations.getTranslations();
  return [
    { type: 'divider', name: 'resourceDefaults', label: t('admin.defaults', {}) },
    {
      type: 'number',
      name: 'defaultCpuCores',
      label: t('admin.cpu', {}),
      description: t('admin.cpuDescription', {}),
      required: true,
      props: { min: 0.01, max: 1024, decimalScale: 2, step: 0.25 },
    },
    {
      type: 'size',
      name: 'defaultMemoryMib',
      label: t('admin.memory', {}),
      description: t('admin.memoryDescription', {}),
      required: true,
      mode: 'mb',
      min: 1,
    },
    {
      type: 'size',
      name: 'defaultDiskMib',
      label: t('admin.disk', {}),
      description: t('admin.diskDescription', {}),
      required: true,
      mode: 'mb',
      min: 1,
    },
  ];
}

export function poolDefaultFields(): FieldDef<NodeFormValues>[] {
  const { t } = translations.getTranslations();
  return [
    { type: 'divider', name: 'poolResourceDefaults', label: t('admin.poolDefaults', {}) },
    {
      type: 'custom',
      name: 'poolDefaultsDescription',
      colSpan: 'full',
      render: () => (
        <Text size='sm' c='dimmed'>
          {t('admin.poolDefaultsDescription', {})}
        </Text>
      ),
    },
    {
      type: 'number',
      name: 'defaultPoolCpuCores',
      label: t('forms.poolCpuCores', {}),
      required: true,
      props: { min: 0.01, max: 1024, decimalScale: 2, step: 0.25 },
    },
    {
      type: 'size',
      name: 'defaultPoolMemoryMib',
      label: t('forms.poolMemoryMib', {}),
      required: true,
      mode: 'mb',
      min: 1,
    },
    {
      type: 'size',
      name: 'defaultPoolDiskMib',
      label: t('forms.poolDiskMib', {}),
      required: true,
      mode: 'mb',
      min: 1,
    },
    {
      type: 'number',
      name: 'defaultPoolMaxDatabases',
      label: t('forms.poolMaxDatabases', {}),
      required: true,
      props: { min: 1, max: 1024, allowDecimal: false },
    },
  ];
}
