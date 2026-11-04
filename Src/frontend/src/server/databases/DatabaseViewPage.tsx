import {
  faArrowLeft,
  faArrowsRotate,
  faEllipsisVertical,
  faKey,
  faLock,
  faTrash,
} from '@fortawesome/free-solid-svg-icons';
import { FontAwesomeIcon } from '@fortawesome/react-fontawesome';
import { Group, Menu } from '@mantine/core';
import { useEffect, useState } from 'react';
import { useNavigate, useParams } from 'react-router';
import { httpErrorToHuman } from '@/api/axios.ts';
import ActionIcon from '@/elements/buttons/ActionIcon.tsx';
import Button from '@/elements/buttons/Button.tsx';
import ServerContentContainer from '@/elements/containers/ServerContentContainer.tsx';
import Alert from '@/elements/feedback/Alert.tsx';
import Spinner from '@/elements/feedback/Spinner.tsx';
import { useServerCan } from '@/plugins/usePermissions.ts';
import { useToast } from '@/providers/ToastProvider.tsx';
import { useServerStore } from '@/stores/server.ts';
import { reconcileDatabase } from '../../api/client.ts';
import { dbevMutationFailure } from '../../api/contracts/mutationErrors.ts';
import translations from '../../translations.ts';
import DatabaseWorkspace from './DatabaseWorkspace.tsx';
import { databaseActionPolicy } from './databaseActionPolicy.ts';
import { serverHasDatabasesEverywhere, useDatabasesEverywhere } from './databaseQuery.ts';
import DatabaseCredentialsModal from './modals/DatabaseCredentialsModal.tsx';
import DatabaseDeleteModal from './modals/DatabaseDeleteModal.tsx';
import ResetDatabasePasswordModal from './modals/ResetDatabasePasswordModal.tsx';

export default function DatabaseViewPage() {
  const { t } = translations.useTranslations();
  const { addToast } = useToast();
  const { database: databaseUuid } = useParams<{ database: string }>();
  const navigate = useNavigate();
  const server = useServerStore((state) => state.server);
  const canRead = useServerCan('databases-everywhere.read');
  const canCredentials = useServerCan('databases-everywhere.credentials');
  const canUpdate = useServerCan('databases-everywhere.update');
  const canDelete = useServerCan('databases-everywhere.delete');
  const [openModal, setOpenModal] = useState<'credentials' | 'delete' | 'password' | null>(null);
  const [headerActions, setHeaderActions] = useState<HTMLDivElement | null>(null);
  const [credentialDatabase, setCredentialDatabase] = useState<typeof database>(undefined);
  const enabled = serverHasDatabasesEverywhere(server);
  const query = useDatabasesEverywhere(server.uuid, canRead && enabled);
  const database = query.data?.databases.find((item) => item.uuid === databaseUuid);
  const listPath = `/server/${server.uuidShort}/databases`;

  useEffect(() => {
    if (!enabled || (query.data && !database)) {
      navigate(listPath, { replace: true });
    }
  }, [database, enabled, listPath, navigate, query.data]);

  if (!enabled || !query.data || !database) {
    return (
      <ServerContentContainer title={t('server.title', {})} hideTitleComponent>
        {query.error ? <Alert color='red'>{httpErrorToHuman(query.error)}</Alert> : <Spinner.Centered />}
      </ServerContentContainer>
    );
  }

  const onDeleted = () => {
    navigate(listPath, { replace: true });
    void query.refetch();
  };
  const policy = databaseActionPolicy(database.status, {
    scannerRestartBlocked: database.metadata.disk_scanner_restart_blocked === true,
    deploymentMode: database.deployment_mode,
    migrationActive: database.migration_active,
  });
  const mutationBlocked = !database.mutations_allowed;

  return (
    <>
      <DatabaseCredentialsModal
        database={credentialDatabase ?? database}
        opened={openModal === 'credentials'}
        onClose={() => {
          setCredentialDatabase(undefined);
          setOpenModal(null);
        }}
      />
      <ResetDatabasePasswordModal
        server={server.uuid}
        database={database}
        opened={openModal === 'password'}
        onClose={() => setOpenModal(null)}
        onRefresh={() => query.refetch()}
        onReset={(refreshed) => {
          setCredentialDatabase(refreshed);
          setOpenModal('credentials');
          void query.refetch();
        }}
      />
      <DatabaseDeleteModal
        server={server.uuid}
        database={database}
        opened={openModal === 'delete'}
        onClose={() => setOpenModal(null)}
        onDeleted={onDeleted}
        onRefresh={() => query.refetch()}
      />
      <ServerContentContainer
        title={database.display_name}
        subtitle={database.protocol_label}
        contentRight={
          <Group gap='xs'>
            <div ref={setHeaderActions} className='contents' />
            <Menu position='bottom-end' width={260} shadow='md'>
              <Menu.Target>
                <ActionIcon variant='default' size='input-sm' aria-label='Database actions'>
                  <FontAwesomeIcon icon={faEllipsisVertical} />
                </ActionIcon>
              </Menu.Target>
              <Menu.Dropdown>
                {canCredentials && (
                  <Menu.Item leftSection={<FontAwesomeIcon icon={faKey} />} onClick={() => setOpenModal('credentials')}>
                    {t('server.credentials', {})}
                  </Menu.Item>
                )}
                {canUpdate && (
                  <Menu.Item
                    disabled={mutationBlocked || !policy.reconcile}
                    leftSection={<FontAwesomeIcon icon={faArrowsRotate} />}
                    onClick={async () => {
                      try {
                        await reconcileDatabase(server.uuid, database.uuid);
                        addToast(t('server.operationQueued', {}), 'success');
                        await query.refetch();
                      } catch (error) {
                        const failure = dbevMutationFailure(error, httpErrorToHuman(error));
                        if (failure.requiresReconciliation) await query.refetch();
                        addToast(
                          failure.retryable
                            ? `${failure.message} ${t('server.checkStateBeforeRetry', {})}.`
                            : failure.message,
                          'error',
                        );
                      }
                    }}
                  >
                    {t('server.reconcile', {})}
                  </Menu.Item>
                )}
                {canUpdate && canCredentials && (
                  <Menu.Item
                    disabled={mutationBlocked || !policy.resetCredential}
                    leftSection={<FontAwesomeIcon icon={faLock} />}
                    onClick={() => setOpenModal('password')}
                  >
                    {database.protocol === 'qdrant' ? t('server.resetApiKey', {}) : t('server.resetPassword', {})}
                  </Menu.Item>
                )}
                {canDelete && <Menu.Divider />}
                {canDelete && (
                  <Menu.Item
                    color='red'
                    disabled={mutationBlocked || !policy.delete}
                    leftSection={<FontAwesomeIcon icon={faTrash} />}
                    onClick={() => setOpenModal('delete')}
                  >
                    {t('common.delete', {})}
                  </Menu.Item>
                )}
              </Menu.Dropdown>
            </Menu>
            <Button
              variant='default'
              leftSection={<FontAwesomeIcon icon={faArrowLeft} />}
              onClick={() => navigate(listPath)}
            >
              {t('server.backToDatabases', {})}
            </Button>
          </Group>
        }
      >
        {mutationBlocked && (
          <Alert color='yellow' title='Read-only compatibility mode' mb='md'>
            {database.mutation_block_reason ||
              'This database remains visible for diagnostics, but state-changing actions are disabled until its DBEV node matches API 0.17.0.'}
          </Alert>
        )}
        <DatabaseWorkspace
          key={database.uuid}
          server={server.uuid}
          database={database}
          onChanged={() => query.refetch()}
          onDeleted={onDeleted}
          onRotatePassword={() => setOpenModal('password')}
          headerActions={headerActions}
        />
      </ServerContentContainer>
    </>
  );
}
