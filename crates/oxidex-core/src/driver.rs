use crate::{
    PostgresConfig, ProfileId, SessionError, SessionId, SessionManager, SessionState,
    execution::{
        CancelStatus, ExecutionError, ExecutionRequest, ExecutionStream, QueryId, TransactionState,
    },
};
use std::future::Future;

/// Engine-facing session operations. A driver owns the session registry and its admission limits.
/// The native engine authorizes each operation before dispatching it.
pub trait SessionLifecycle: Send + Sync + 'static {
    type Config: Send;

    /// Register an idle session without opening a socket.
    fn create_session(&self, profile: ProfileId) -> Result<SessionId, SessionError>;

    /// Connect on explicit demand using fresh settings. Never retry an operation.
    fn connect(
        &self,
        id: SessionId,
        config: Self::Config,
    ) -> impl Future<Output = Result<(), SessionError>> + Send;

    fn state(&self, id: SessionId) -> SessionState;

    /// Return success only when cleanup is confirmed.
    fn close(&self, id: SessionId) -> impl Future<Output = Result<(), SessionError>> + Send;

    /// Permanently close admission and confirm cleanup of all sessions.
    fn shutdown(&self) -> impl Future<Output = Result<(), SessionError>> + Send;
}

pub trait SessionDriver: SessionLifecycle {
    /// Report unknown while the protocol cannot provide a synchronized transaction state.
    fn transaction_state(&self, id: SessionId) -> TransactionState;

    /// Admit immediately or return an error. The bounded stream exposes the terminal report
    /// independently of draining its ordered events.
    fn execute(&self, request: ExecutionRequest) -> Result<ExecutionStream, ExecutionError>;

    /// Request cancellation for the active query only. The terminal report records the outcome.
    fn cancel(&self, id: SessionId, query: QueryId) -> CancelStatus;
}

impl SessionLifecycle for SessionManager {
    type Config = PostgresConfig;

    fn create_session(&self, profile: ProfileId) -> Result<SessionId, SessionError> {
        self.create_session(profile)
    }

    async fn connect(&self, id: SessionId, config: Self::Config) -> Result<(), SessionError> {
        self.connect(id, config).await
    }

    fn state(&self, id: SessionId) -> SessionState {
        self.state(id)
    }

    async fn close(&self, id: SessionId) -> Result<(), SessionError> {
        self.close(id).await
    }

    async fn shutdown(&self) -> Result<(), SessionError> {
        self.shutdown().await
    }
}

impl SessionDriver for SessionManager {
    fn transaction_state(&self, id: SessionId) -> TransactionState {
        self.transaction_state(id)
    }

    fn execute(&self, request: ExecutionRequest) -> Result<ExecutionStream, ExecutionError> {
        self.execute(request)
    }

    fn cancel(&self, id: SessionId, query: QueryId) -> CancelStatus {
        self.cancel(id, query)
    }
}
