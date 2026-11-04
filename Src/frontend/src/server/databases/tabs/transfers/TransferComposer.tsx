import { Group, SimpleGrid, Stack, Text } from '@mantine/core';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, useEffect, useMemo, useState } from 'react';
import { httpErrorToHuman } from '@/api/axios.ts';
import Button from '@/elements/buttons/Button.tsx';
import { ServerCan } from '@/elements/Can.tsx';
import Alert from '@/elements/feedback/Alert.tsx';
import Checkbox from '@/elements/input/Checkbox.tsx';
import Select from '@/elements/input/Select.tsx';
import Switch from '@/elements/input/Switch.tsx';
import SegmentedControl from '@/elements/layout/SegmentedControl.tsx';
import { Modal, ModalFooter } from '@/elements/modals/Modal.tsx';
import { useToast } from '@/providers/ToastProvider.tsx';
import {
  deleteStagedUpload,
  getArtifacts,
  getDatabaseStatus,
  getStagedUploads,
  getTransferJobs,
  queueArtifactImport,
  queueExport,
  queueRemoteImport,
} from '../../../../api/client.ts';
import { type DbevMutationFailure, dbevMutationFailure } from '../../../../api/contracts/mutationErrors.ts';
import type {
  ArtifactRecord,
  DatabaseRecord,
  TemporaryUploadRecord,
  TransferSelection,
} from '../../../../api/types.ts';
import { formatBytes, recordId, recordsFromResult } from '../../../../components/common.tsx';
import { supportsSelectiveExport, supportsSelectiveImport } from '../../../../components/protocols.ts';
import MutationFailureAlert from '../../../components/MutationFailureAlert.tsx';
import { artifactCapacityGuidance } from './artifactDownloads.ts';
import ComputerUploadPanel from './ComputerUploadPanel.tsx';
import RemoteSourceFields from './RemoteSourceFields.tsx';
import SelectionEditor from './SelectionEditor.tsx';
import {
  archiveFormatLabel,
  buildRemoteSource,
  buildSelection,
  defaultRemote,
  type ImportArchiveChoice,
  remoteCredentialError,
  remoteImportSourceState,
  resolveImportArchiveFormat,
} from './transferUtils.ts';
import { apiSupportsTemporaryUploads, cancellationDeletesUpload } from './uploadContracts.ts';

type ImportSource = 'computer' | 'saved' | 'remote';
type SavedSourceKind = 'artifact' | 'staged';
type SavedOption = { value: string; label: string; filename: string; kind: SavedSourceKind; state?: string };

export interface ImportPreset {
  revision: number;
  id: string;
  kind?: SavedSourceKind;
}

export default function TransferComposer({
  server,
  database,
  mode,
  preset,
  onQueued,
  onReadyUploadChange,
}: {
  mode: 'export' | 'import';
  server: string;
  database: DatabaseRecord;
  preset?: ImportPreset | null;
  onQueued: () => void;
  onReadyUploadChange?: (upload: TemporaryUploadRecord | null) => void;
}) {
  const { addToast } = useToast();
  const queryClient = useQueryClient();
  const [action, setAction] = useState<string | null>(null);
  const [failure, setFailure] = useState<DbevMutationFailure | null>(null);
  const [checkingState, setCheckingState] = useState(false);

  const [exportFormat, setExportFormat] = useState('plain');
  const [selectiveExport, setSelectiveExport] = useState(false);
  const [exportInclude, setExportInclude] = useState<string[]>([]);
  const [exportExclude, setExportExclude] = useState<string[]>([]);

  const [sourceType, setSourceType] = useState<ImportSource>(() => (preset ? 'saved' : 'computer'));
  const [savedId, setSavedId] = useState(preset?.id ?? '');
  const [archiveChoice, setArchiveChoice] = useState<ImportArchiveChoice>('auto');
  const [importMode, setImportMode] = useState<'merge' | 'wipe'>('merge');
  const [wipeConfirmed, setWipeConfirmed] = useState(false);
  const [selectiveImport, setSelectiveImport] = useState(false);
  const [importInclude, setImportInclude] = useState<string[]>([]);
  const [importExclude, setImportExclude] = useState<string[]>([]);
  const [remote, setRemote] = useState(() => defaultRemote(database.protocol));
  const [readyUpload, setReadyUpload] = useState<TemporaryUploadRecord | null>(null);
  const [pendingSource, setPendingSource] = useState<ImportSource | null>(null);
  const [discardingUpload, setDiscardingUpload] = useState(false);

  const artifactsQuery = useQuery({
    queryKey: ['dbev', server, database.uuid, 'artifacts'],
    queryFn: () => getArtifacts(server, database.uuid),
    staleTime: 30_000,
    refetchOnWindowFocus: false,
  });
  const uploadsQuery = useQuery({
    queryKey: ['dbev', server, database.uuid, 'staged-uploads'],
    queryFn: () => getStagedUploads(server, database.uuid),
    retry: false,
    staleTime: 15_000,
    refetchOnMount: 'always',
    refetchOnReconnect: true,
    refetchOnWindowFocus: false,
  });
  const artifacts = recordsFromResult(artifactsQuery.data, ['artifacts', 'items', 'data']) as ArtifactRecord[];
  const savedOptions = useMemo<SavedOption[]>(
    () => [
      ...(uploadsQuery.data?.staged_uploads ?? []).map((upload) => ({
        value: upload.id,
        label: `${upload.original_name} · operator staged · ${formatBytes(upload.size_bytes)}`,
        filename: upload.original_name,
        kind: 'staged' as const,
      })),
      ...artifacts.flatMap((artifact): SavedOption[] => {
        const id = recordId(artifact);
        return id
          ? [
              {
                value: id,
                label: `${id} · export · ${formatBytes(artifact.size_bytes)}`,
                filename: id,
                kind: 'artifact',
              },
            ]
          : [];
      }),
    ],
    [artifacts, uploadsQuery.data],
  );
  const selectedSaved = savedOptions.find((option) => option.value === savedId) ?? null;
  const computerAvailable =
    uploadsQuery.data?.available === true && apiSupportsTemporaryUploads(uploadsQuery.data.api_version);
  const remoteImportState = remoteImportSourceState(database.remote_import_enabled);

  useEffect(() => {
    if (!preset) return;
    setSourceType('saved');
    setSavedId(preset.id);
  }, [preset]);
  useEffect(() => {
    if (!savedId && savedOptions[0]) setSavedId(savedOptions[0].value);
  }, [savedId, savedOptions]);
  useEffect(() => onReadyUploadChange?.(readyUpload), [onReadyUploadChange, readyUpload]);
  useEffect(() => {
    if (uploadsQuery.data?.available === false && sourceType === 'computer') setSourceType('saved');
  }, [sourceType, uploadsQuery.data?.available]);
  useEffect(() => {
    const kind = sourceType === 'remote' ? 'remote' : 'artifact';
    if (!supportsSelectiveImport(database.protocol, kind)) setSelectiveImport(false);
  }, [database.protocol, selectedSaved?.kind, sourceType]);
  useEffect(() => setWipeConfirmed(false), [importMode]);
  useEffect(() => {
    if (!database.remote_import_enabled && sourceType === 'remote') setSourceType('saved');
  }, [database.remote_import_enabled, sourceType]);
  useEffect(() => {
    if (!database.remote_import_allow_plaintext && !remote.tls) {
      setRemote((current) => ({ ...current, tls: true }));
    }
  }, [database.remote_import_allow_plaintext, remote.tls]);

  const mutate = async (name: string, operation: () => Promise<unknown>) => {
    setAction(name);
    setFailure(null);
    return await (async () => {
      try {
        await operation();
        addToast('Transfer queued.', 'success');
        onQueued();
        return true;
      } catch (error) {
        const nextFailure = dbevMutationFailure(error, httpErrorToHuman(error));
        const capacityMessage = name === 'export' ? artifactCapacityGuidance(nextFailure) : null;
        const presentedFailure = capacityMessage ? { ...nextFailure, message: capacityMessage } : nextFailure;
        setFailure(presentedFailure);
        if (!presentedFailure.retryable) addToast(presentedFailure.message, 'error');
        if (nextFailure.status === 404 || nextFailure.status === 409) await uploadsQuery.refetch();
        if (name === 'export' && nextFailure.status === 409) {
          await Promise.allSettled([
            artifactsQuery.refetch(),
            queryClient.invalidateQueries({ queryKey: ['dbev', server, database.uuid, 'transfer-jobs'] }),
          ]);
        }
        return false;
      }
    })().finally(() => {
      setAction(null);
    });
  };

  const doExport = (event: FormEvent) => {
    event.preventDefault();
    let selection: TransferSelection | undefined;
    try {
      selection = selectiveExport ? buildSelection(exportInclude, exportExclude) : undefined;
    } catch (error) {
      addToast(String(error), 'error');
      return;
    }
    void mutate('export', () => queueExport(server, database.uuid, database.protocol, exportFormat, selection));
  };

  const doImport = async (event: FormEvent) => {
    event.preventDefault();
    if (importMode === 'wipe' && !physicalArtifact && !wipeConfirmed) return;
    let selection: TransferSelection | undefined;
    try {
      selection = selectiveImport ? buildSelection(importInclude, importExclude) : undefined;
    } catch (error) {
      addToast(String(error), 'error');
      return;
    }

    if (sourceType === 'remote') {
      const source = buildRemoteSource(database.protocol, remote);
      await mutate('import', () => queueRemoteImport(server, database.uuid, source, importMode, selection));
      setRemote((current) => ({ ...current, password: '', apiKey: '' }));
      return;
    }
    if (!selectedSaved) return;
    await mutate('import', () =>
      queueArtifactImport(
        server,
        database.uuid,
        selectedSaved.value,
        importMode,
        resolveImportArchiveFormat(database.protocol, selectedSaved.filename, archiveChoice),
        selection,
      ),
    );
  };

  const physicalArtifact = sourceType === 'saved' && ['redis', 'valkey', 'qdrant'].includes(database.protocol);
  const importSourceKind = sourceType === 'remote' ? 'remote' : 'artifact';
  const remoteSecretError = sourceType === 'remote' ? remoteCredentialError(database.protocol, remote) : null;
  const importDisabled =
    action !== null ||
    !database.mutations_allowed ||
    (sourceType === 'saved' && !selectedSaved) ||
    (sourceType === 'remote' && !remote.host.trim()) ||
    Boolean(remoteSecretError) ||
    (importMode === 'wipe' && !physicalArtifact && !wipeConfirmed);

  return (
    <Stack gap='md'>
      <MutationFailureAlert
        failure={failure}
        checking={checkingState}
        onCheck={() => {
          setCheckingState(true);
          void Promise.all([
            getDatabaseStatus(server, database.uuid),
            getTransferJobs(server, database.uuid),
            uploadsQuery.refetch(),
          ])
            .then(() => {
              setFailure(null);
              addToast('Database and transfer state reconciled.', 'success');
            })
            .catch((error) => setFailure(dbevMutationFailure(error, httpErrorToHuman(error))))
            .finally(() => setCheckingState(false));
        }}
      />

      {mode === 'export' ? (
        <form onSubmit={doExport}>
          <Stack gap='md'>
            {database.stream_exports_only && (
              <Text size='sm' c='dimmed'>
                The export can be downloaded once from History. It is deleted after download or after one hour.
              </Text>
            )}
            <SimpleGrid cols={{ base: 1, md: 2 }}>
              {!['redis', 'valkey', 'qdrant'].includes(database.protocol) ? (
                <Select
                  label='Compression'
                  value={exportFormat}
                  onChange={(value) => value && setExportFormat(value)}
                  data={
                    database.protocol === 'mongodb'
                      ? [
                          { value: 'plain', label: 'Native gzip' },
                          { value: 'bzip2', label: 'Native gzip with Bzip2 wrapper' },
                        ]
                      : [
                          { value: 'plain', label: 'Uncompressed' },
                          { value: 'gzip', label: 'Gzip' },
                          { value: 'bzip2', label: 'Bzip2' },
                        ]
                  }
                />
              ) : (
                <Text size='sm' c='dimmed'>
                  This database is exported as one native archive.
                </Text>
              )}
              {supportsSelectiveExport(database.protocol) && (
                <div className='flex h-9 items-center self-end'>
                  <Switch
                    label='Export selected objects only'
                    checked={selectiveExport}
                    onChange={(event) => setSelectiveExport(event.currentTarget.checked)}
                  />
                </div>
              )}
            </SimpleGrid>
            {selectiveExport && (
              <SelectionEditor
                server={server}
                database={database.uuid}
                protocol={database.protocol}
                operation='export'
                discover
                include={exportInclude}
                exclude={exportExclude}
                onInclude={setExportInclude}
                onExclude={setExportExclude}
              />
            )}
            <Group justify='flex-end'>
              <ServerCan action='databases-everywhere.export'>
                <Button
                  type='submit'
                  loading={action === 'export'}
                  disabled={!database.mutations_allowed || (selectiveExport && !exportInclude.length)}
                >
                  Start export
                </Button>
              </ServerCan>
            </Group>
          </Stack>
        </form>
      ) : (
        <div>
          <SegmentedControl
            fullWidth
            disabled={!database.mutations_allowed}
            value={sourceType}
            onChange={(value) => {
              const next = value as ImportSource;
              if (sourceType === 'computer' && next !== 'computer' && readyUpload) {
                setPendingSource(next);
              } else {
                setSourceType(next);
              }
            }}
            data={[
              ...(computerAvailable || uploadsQuery.isPending ? [{ value: 'computer', label: 'Upload file' }] : []),
              { value: 'saved', label: 'Saved file' },
              { value: 'remote', label: 'Another database', disabled: remoteImportState.disabled },
            ]}
          />

          <div className='flex min-h-[26rem] flex-col'>
            {remoteImportState.message && (
              <Alert color='yellow' mt='md'>
                {remoteImportState.message}
              </Alert>
            )}

            {sourceType === 'computer' ? (
              <ServerCan action='databases-everywhere.import'>
                <Stack mt='lg'>
                  <ComputerUploadPanel
                    server={server}
                    database={database}
                    data={uploadsQuery.data}
                    loading={uploadsQuery.isPending}
                    error={uploadsQuery.error}
                    refetch={uploadsQuery.refetch}
                    onQueued={onQueued}
                    onReadyUploadChange={setReadyUpload}
                  />
                </Stack>
              </ServerCan>
            ) : (
              <form onSubmit={(event) => void doImport(event)} className='flex flex-1 flex-col'>
                <Stack gap='md' mt='lg'>
                  {sourceType === 'saved' && (
                    <>
                      {(artifactsQuery.error || uploadsQuery.error) && (
                        <Alert color='yellow'>
                          Some saved sources could not be loaded:{' '}
                          {httpErrorToHuman(artifactsQuery.error || uploadsQuery.error)}
                        </Alert>
                      )}
                      <Select
                        searchable
                        label='Saved dump or export'
                        data={savedOptions}
                        value={savedId}
                        onChange={(value) => {
                          setSavedId(value || '');
                          setArchiveChoice('auto');
                          setSelectiveImport(false);
                        }}
                        nothingFoundMessage='No saved sources are available.'
                        required
                      />
                    </>
                  )}

                  {sourceType === 'remote' ? (
                    <>
                      <Text size='sm' c='dimmed'>
                        The credentials are only used for this transfer and are not saved.
                      </Text>
                      <RemoteSourceFields
                        protocol={database.protocol}
                        value={remote}
                        onChange={setRemote}
                        allowPlaintext={database.remote_import_allow_plaintext}
                      />
                      {remoteSecretError && <Alert color='red'>{remoteSecretError}</Alert>}
                      {!remote.tls && (
                        <Text size='xs' c='dimmed'>
                          Unencrypted imports only work if the database host allows them.
                        </Text>
                      )}
                    </>
                  ) : (
                    !physicalArtifact &&
                    selectedSaved && (
                      <Select
                        label='Archive wrapper'
                        description={`Detected: ${archiveFormatLabel(database.protocol, selectedSaved.filename)}`}
                        value={archiveChoice}
                        onChange={(value) => value && setArchiveChoice(value as ImportArchiveChoice)}
                        data={[
                          { value: 'auto', label: 'Detect from filename' },
                          { value: 'unwrapped', label: 'Unwrapped dump' },
                          { value: 'gzip', label: 'Gzip' },
                          { value: 'bzip2', label: 'Bzip2' },
                          { value: 'tar', label: 'Tar' },
                          { value: 'tar.gz', label: 'Tar + gzip' },
                          { value: 'zip', label: 'Zip' },
                        ]}
                      />
                    )
                  )}

                  {physicalArtifact ? (
                    <Alert color='yellow'>This archive replaces the whole database.</Alert>
                  ) : (
                    <SimpleGrid cols={{ base: 1, md: 2 }}>
                      <Select
                        label='Import behavior'
                        value={importMode}
                        onChange={(value) => value && setImportMode(value as typeof importMode)}
                        data={[
                          { value: 'merge', label: 'Merge with existing data' },
                          { value: 'wipe', label: 'Clear target, then import' },
                        ]}
                      />
                      {supportsSelectiveImport(database.protocol, importSourceKind) && (
                        <div className='flex h-9 items-center self-end'>
                          <Switch
                            label='Import selected objects only'
                            checked={selectiveImport}
                            onChange={(event) => setSelectiveImport(event.currentTarget.checked)}
                          />
                        </div>
                      )}
                    </SimpleGrid>
                  )}
                  {selectiveImport && (
                    <SelectionEditor
                      server={server}
                      database={database.uuid}
                      protocol={database.protocol}
                      operation='import'
                      discover={false}
                      include={importInclude}
                      exclude={importExclude}
                      onInclude={setImportInclude}
                      onExclude={setImportExclude}
                    />
                  )}
                  {importMode === 'wipe' && !physicalArtifact && (
                    <Alert color='red' title='This can remove existing data'>
                      <Checkbox
                        checked={wipeConfirmed}
                        onChange={(event) => setWipeConfirmed(event.currentTarget.checked)}
                        label='I understand that DBEV clears the target database before importing.'
                      />
                    </Alert>
                  )}
                </Stack>
                <Group justify='flex-end' mt='auto' pt='lg'>
                  <ServerCan action='databases-everywhere.import'>
                    <Button type='submit' loading={action === 'import'} disabled={importDisabled}>
                      Start import
                    </Button>
                  </ServerCan>
                </Group>
              </form>
            )}
          </div>
        </div>
      )}

      <Modal
        opened={pendingSource !== null}
        onClose={() => {
          setPendingSource(null);
        }}
        title='Cancel this upload import?'
      >
        <Text>
          <strong>{readyUpload?.original_filename}</strong> has not been accepted by an import job. Canceling deletes
          the temporary upload from the database host.
        </Text>
        <ModalFooter>
          <Button
            color='red'
            loading={discardingUpload}
            onClick={async () => {
              if (!readyUpload || !pendingSource || !cancellationDeletesUpload(readyUpload.state, false)) return;
              setDiscardingUpload(true);
              return await (async () => {
                try {
                  await deleteStagedUpload(server, database.uuid, readyUpload.upload_id);
                  await uploadsQuery.refetch();
                  setReadyUpload(null);
                  setSourceType(pendingSource);
                  setPendingSource(null);
                  addToast('Temporary upload discarded.', 'success');
                } catch (cause) {
                  addToast(httpErrorToHuman(cause), 'error');
                }
              })().finally(() => {
                setDiscardingUpload(false);
              });
            }}
          >
            Cancel import and delete
          </Button>
          <Button
            variant='default'
            disabled={discardingUpload}
            onClick={() => {
              setPendingSource(null);
            }}
          >
            Continue import
          </Button>
        </ModalFooter>
      </Modal>
    </Stack>
  );
}
