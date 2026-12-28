//! Generated transport-agnostic service clients from CSIL specification

#![allow(async_fn_in_trait)]

use super::client::ClientError;
use super::codec::*;
use super::types::*;

/// The caller-supplied byte carrier: it performs the call named by `(service, op)`
/// with the already-encoded request bytes and returns the response bytes, or an
/// error. The generated client owns (de)serialization via the codec; the carrier
/// only moves bytes, so it can be HTTP, a queue, or an in-process loop.
pub trait AsyncTransport {
    async fn call(&self, service: &str, op: &str, req: &[u8]) -> Result<Vec<u8>, ClientError>;

    /// Perform a call whose operation declares several reply arms and return
    /// the status-zero reply `variant` with its payload, so the client can
    /// return the success arm or the declared error arm.
    async fn call_reply(
        &self,
        service: &str,
        op: &str,
        req: &[u8],
    ) -> Result<super::client::WireReply, ClientError>;
}

/// Typed client for the Meta service.
pub struct MetaAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> MetaAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// server-info (request/response).
    pub async fn server_info(&self, req: Empty) -> Result<ServerInfo, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Meta", "server-info", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Meta",
            "server-info",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_server_info(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Auth service.
pub struct AuthAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> AuthAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// begin-login (request/response).
    pub async fn begin_login(
        &self,
        req: BeginLoginRequest,
    ) -> Result<BeginLoginResponse, ClientError> {
        let csil_req = match encode_begin_login_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "begin-login", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "begin-login",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_begin_login_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// complete-login (request/response).
    pub async fn complete_login(&self, req: CompleteLoginRequest) -> Result<Session, ClientError> {
        let csil_req = match encode_complete_login_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "complete-login", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "complete-login",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_session(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// create-token (request/response).
    pub async fn create_token(&self, req: CreateTokenRequest) -> Result<ApiToken, ClientError> {
        let csil_req = match encode_create_token_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "create-token", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "create-token",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_api_token(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// revoke-token (request/response).
    pub async fn revoke_token(&self, req: RevokeTokenRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_revoke_token_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "revoke-token", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "revoke-token",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// whoami (request/response).
    pub async fn whoami(&self, req: Empty) -> Result<WhoAmI, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "whoami", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "whoami",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_who_am_i(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// begin-device-login (request/response).
    pub async fn begin_device_login(
        &self,
        req: BeginDeviceRequest,
    ) -> Result<DeviceCode, ClientError> {
        let csil_req = match encode_begin_device_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "begin-device-login", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "begin-device-login",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_device_code(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// poll-device-login (request/response).
    pub async fn poll_device_login(
        &self,
        req: DevicePollRequest,
    ) -> Result<DevicePollResponse, ClientError> {
        let csil_req = match encode_device_poll_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "poll-device-login", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "poll-device-login",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_device_poll_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// exchange-act-as-credential (request/response).
    pub async fn exchange_act_as_credential(
        &self,
        req: ActAsExchangeRequest,
    ) -> Result<ScopedBearer, ClientError> {
        let csil_req = match encode_act_as_exchange_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "exchange-act-as-credential", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "exchange-act-as-credential",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_scoped_bearer(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// scope-set (request/response).
    pub async fn scope_set(
        &self,
        req: ScopeSetRequest,
    ) -> Result<SignedActAsScopeSet, ClientError> {
        let csil_req = match encode_scope_set_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "scope-set", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "scope-set",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_signed_act_as_scope_set(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Browser side of the device flow. Needs a web session.
    pub async fn approve_device_login(&self, req: DeviceApproveRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_device_approve_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "approve-device-login", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "approve-device-login",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// register-key (request/response).
    pub async fn register_key(&self, req: RegisterKeyRequest) -> Result<SshKeyInfo, ClientError> {
        let csil_req = match encode_register_key_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "register-key", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "register-key",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ssh_key_info(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-keys (request/response).
    pub async fn list_keys(&self, req: Empty) -> Result<ListKeysResponse, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "list-keys", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "list-keys",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_keys_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// revoke-key (request/response).
    pub async fn revoke_key(&self, req: KeyRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_key_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "revoke-key", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "revoke-key",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-tokens (request/response).
    pub async fn list_tokens(&self, req: Empty) -> Result<ListTokensResponse, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "list-tokens", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "list-tokens",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_tokens_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// logout (request/response).
    pub async fn logout(&self, req: Empty) -> Result<Ok, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "logout", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "logout",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// GitHub account link of the caller (see GithubLink).
    pub async fn github_link_status(&self, req: Empty) -> Result<GithubLink, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "github-link-status", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "github-link-status",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_github_link(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-github-token (request/response).
    pub async fn set_github_token(
        &self,
        req: SetGithubTokenRequest,
    ) -> Result<GithubLink, ClientError> {
        let csil_req = match encode_set_github_token_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "set-github-token", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "set-github-token",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_github_link(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// unlink-github (request/response).
    pub async fn unlink_github(&self, req: Empty) -> Result<Ok, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "unlink-github", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "unlink-github",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// The caller's display preferences (defaults when none are saved).
    pub async fn get_preferences(&self, req: Empty) -> Result<Preferences, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "get-preferences", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "get-preferences",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_preferences(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Save the given fields; absent fields keep their value.
    pub async fn set_preferences(
        &self,
        req: SetPreferencesRequest,
    ) -> Result<Preferences, ClientError> {
        let csil_req = match encode_set_preferences_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "set-preferences", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "set-preferences",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_preferences(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// local-login (request/response).
    pub async fn local_login(&self, req: LocalLoginRequest) -> Result<Session, ClientError> {
        let csil_req = match encode_local_login_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "local-login", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "local-login",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_session(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// local-account (request/response).
    pub async fn local_account(&self, req: Empty) -> Result<LocalAccount, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "local-account", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "local-account",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_local_account(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// change-local-password (request/response).
    pub async fn change_local_password(
        &self,
        req: ChangeLocalPasswordRequest,
    ) -> Result<Ok, ClientError> {
        let csil_req = match encode_change_local_password_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Auth", "change-local-password", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Auth",
            "change-local-password",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Orgs service.
pub struct OrgsAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> OrgsAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// create (request/response).
    pub async fn create(&self, req: CreateOrgRequest) -> Result<Org, ClientError> {
        let csil_req = match encode_create_org_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "create", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "create",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_org(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// get (request/response).
    pub async fn get(&self, req: GetOrgRequest) -> Result<Org, ClientError> {
        let csil_req = match encode_get_org_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self.transport.call_reply("Orgs", "get", &csil_req).await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "get",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_org(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Shared organizations and the caller's own personal organization.
    /// Another person's personal organization is read with `get`.
    pub async fn list(&self, req: ListOrgsRequest) -> Result<OrgPage, ClientError> {
        let csil_req = match encode_list_orgs_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self.transport.call_reply("Orgs", "list", &csil_req).await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "list",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_org_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// update (request/response).
    pub async fn update(&self, req: UpdateOrgRequest) -> Result<Org, ClientError> {
        let csil_req = match encode_update_org_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "update", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "update",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_org(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-member (request/response).
    pub async fn set_member(&self, req: SetOrgMemberRequest) -> Result<OrgMember, ClientError> {
        let csil_req = match encode_set_org_member_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "set-member", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "set-member",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_org_member(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// remove-member (request/response).
    pub async fn remove_member(&self, req: RemoveOrgMemberRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_remove_org_member_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "remove-member", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "remove-member",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-members (request/response).
    pub async fn list_members(
        &self,
        req: ListOrgMembersRequest,
    ) -> Result<OrgMemberPage, ClientError> {
        let csil_req = match encode_list_org_members_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "list-members", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "list-members",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_org_member_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// create-team (request/response).
    pub async fn create_team(&self, req: CreateTeamRequest) -> Result<Team, ClientError> {
        let csil_req = match encode_create_team_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "create-team", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "create-team",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_team(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// delete-team (request/response).
    pub async fn delete_team(&self, req: TeamRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_team_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "delete-team", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "delete-team",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-team-member (request/response).
    pub async fn set_team_member(&self, req: SetTeamMemberRequest) -> Result<Team, ClientError> {
        let csil_req = match encode_set_team_member_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "set-team-member", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "set-team-member",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_team(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-teams (request/response).
    pub async fn list_teams(&self, req: GetOrgRequest) -> Result<ListTeamsResponse, ClientError> {
        let csil_req = match encode_get_org_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "list-teams", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "list-teams",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_teams_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Make the caller's personal organization. Every signed-in identity
    /// can have one; no instance role is necessary.
    pub async fn create_personal(&self, req: CreatePersonalOrgRequest) -> Result<Org, ClientError> {
        let csil_req = match encode_create_personal_org_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Orgs", "create-personal", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Orgs",
            "create-personal",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_org(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Repos service.
pub struct ReposAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> ReposAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// create (request/response).
    pub async fn create(&self, req: CreateRepoRequest) -> Result<Repo, ClientError> {
        let csil_req = match encode_create_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "create", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "create",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// get (request/response).
    pub async fn get(&self, req: GetRepoRequest) -> Result<Repo, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self.transport.call_reply("Repos", "get", &csil_req).await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "get",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list (request/response).
    pub async fn list(&self, req: ListReposRequest) -> Result<RepoPage, ClientError> {
        let csil_req = match encode_list_repos_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "list", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "list",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// update (request/response).
    pub async fn update(&self, req: UpdateRepoRequest) -> Result<Repo, ClientError> {
        let csil_req = match encode_update_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "update", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "update",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// fork (request/response).
    pub async fn fork(&self, req: ForkRequest) -> Result<Repo, ClientError> {
        let csil_req = match encode_fork_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "fork", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "fork",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-refs (request/response).
    pub async fn list_refs(&self, req: ListRefsRequest) -> Result<ListRefsResponse, ClientError> {
        let csil_req = match encode_list_refs_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "list-refs", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "list-refs",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_refs_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// log (request/response).
    pub async fn log(&self, req: LogRequest) -> Result<CommitPage, ClientError> {
        let csil_req = match encode_log_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self.transport.call_reply("Repos", "log", &csil_req).await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "log",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_commit_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// tree (request/response).
    pub async fn tree(&self, req: TreeRequest) -> Result<TreeResponse, ClientError> {
        let csil_req = match encode_tree_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "tree", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "tree",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_tree_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// blob (request/response).
    pub async fn blob(&self, req: BlobRequest) -> Result<BlobResponse, ClientError> {
        let csil_req = match encode_blob_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "blob", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "blob",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_blob_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// diff (request/response).
    pub async fn diff(&self, req: DiffRequest) -> Result<DiffResponse, ClientError> {
        let csil_req = match encode_diff_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "diff", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "diff",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_diff_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// delete (request/response).
    pub async fn delete(&self, req: DeleteRepoRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_delete_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "delete", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "delete",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// update-ref (request/response).
    pub async fn update_ref(&self, req: UpdateRefRequest) -> Result<RefInfo, ClientError> {
        let csil_req = match encode_update_ref_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "update-ref", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "update-ref",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ref_info(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// get-commit (request/response).
    pub async fn get_commit(&self, req: GetCommitRequest) -> Result<Commit, ClientError> {
        let csil_req = match encode_get_commit_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "get-commit", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "get-commit",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_commit(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-grant (request/response).
    pub async fn set_grant(&self, req: SetGrantRequest) -> Result<Grant, ClientError> {
        let csil_req = match encode_set_grant_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "set-grant", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "set-grant",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_grant(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// remove-grant (request/response).
    pub async fn remove_grant(&self, req: RemoveGrantRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_remove_grant_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "remove-grant", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "remove-grant",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-grants (request/response).
    pub async fn list_grants(
        &self,
        req: GetRepoRequest,
    ) -> Result<ListGrantsResponse, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "list-grants", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "list-grants",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_grants_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-protection (request/response).
    pub async fn set_protection(
        &self,
        req: SetProtectionRequest,
    ) -> Result<BranchProtection, ClientError> {
        let csil_req = match encode_set_protection_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "set-protection", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "set-protection",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_branch_protection(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// remove-protection (request/response).
    pub async fn remove_protection(&self, req: RemoveProtectionRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_remove_protection_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "remove-protection", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "remove-protection",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-protections (request/response).
    pub async fn list_protections(
        &self,
        req: GetRepoRequest,
    ) -> Result<ListProtectionsResponse, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "list-protections", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "list-protections",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_protections_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Pack every object reachable from the current refs that no live segment
    /// holds, and upload it as one new segment. Use it for history that was
    /// written before the object store existed. Repeatable; no-op when covered.
    pub async fn capture_history(&self, req: GetRepoRequest) -> Result<CaptureReport, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "capture-history", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "capture-history",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_capture_report(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Direct forks of the repository that the caller can see, on this
    /// instance. A pull request into the repository may come from one.
    pub async fn list_forks(&self, req: GetRepoRequest) -> Result<RepoPage, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "list-forks", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "list-forks",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Read the effective repository role for user_id@domain.
    pub async fn get_role(&self, req: GetRoleRequest) -> Result<RepoRoleResponse, ClientError> {
        let csil_req = match encode_get_role_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Repos", "get-role", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Repos",
            "get-role",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo_role_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Labels service.
pub struct LabelsAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> LabelsAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// list (request/response).
    pub async fn list(&self, req: GetRepoRequest) -> Result<LabelList, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Labels", "list", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Labels",
            "list",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_label_list(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// create (request/response).
    pub async fn create(&self, req: CreateLabelRequest) -> Result<Label, ClientError> {
        let csil_req = match encode_create_label_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Labels", "create", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Labels",
            "create",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_label(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// update (request/response).
    pub async fn update(&self, req: UpdateLabelRequest) -> Result<Label, ClientError> {
        let csil_req = match encode_update_label_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Labels", "update", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Labels",
            "update",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_label(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// delete (request/response).
    pub async fn delete(&self, req: LabelRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_label_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Labels", "delete", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Labels",
            "delete",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-labels (request/response).
    pub async fn set_labels(&self, req: SetLabelsRequest) -> Result<LabelList, ClientError> {
        let csil_req = match encode_set_labels_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Labels", "set-labels", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Labels",
            "set-labels",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_label_list(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-assignees (request/response).
    pub async fn set_assignees(&self, req: SetAssigneesRequest) -> Result<Identities, ClientError> {
        let csil_req = match encode_set_assignees_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Labels", "set-assignees", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Labels",
            "set-assignees",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_identities(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Issues service.
pub struct IssuesAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> IssuesAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// open (request/response).
    pub async fn open(&self, req: OpenIssueRequest) -> Result<Issue, ClientError> {
        let csil_req = match encode_open_issue_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "open", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "open",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_issue(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// get (request/response).
    pub async fn get(&self, req: IssueRef) -> Result<Issue, ClientError> {
        let csil_req = match encode_issue_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "get", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "get",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_issue(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list (request/response).
    pub async fn list(&self, req: ListIssuesRequest) -> Result<IssuePage, ClientError> {
        let csil_req = match encode_list_issues_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "list", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "list",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_issue_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// update (request/response).
    pub async fn update(&self, req: UpdateIssueRequest) -> Result<Issue, ClientError> {
        let csil_req = match encode_update_issue_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "update", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "update",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_issue(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// close (request/response).
    pub async fn close(&self, req: IssueRef) -> Result<Issue, ClientError> {
        let csil_req = match encode_issue_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "close", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "close",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_issue(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// reopen (request/response).
    pub async fn reopen(&self, req: IssueRef) -> Result<Issue, ClientError> {
        let csil_req = match encode_issue_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "reopen", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "reopen",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_issue(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// comment (request/response).
    pub async fn comment(&self, req: IssueCommentRequest) -> Result<Comment, ClientError> {
        let csil_req = match encode_issue_comment_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "comment", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "comment",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_comment(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-comments (request/response).
    pub async fn list_comments(&self, req: IssueRef) -> Result<ListCommentsResponse, ClientError> {
        let csil_req = match encode_issue_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "list-comments", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "list-comments",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_comments_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// edit-comment (request/response).
    pub async fn edit_comment(&self, req: EditCommentRequest) -> Result<Comment, ClientError> {
        let csil_req = match encode_edit_comment_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "edit-comment", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "edit-comment",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_comment(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// delete-comment (request/response).
    pub async fn delete_comment(&self, req: DeleteCommentRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_delete_comment_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Issues", "delete-comment", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Issues",
            "delete-comment",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the PullRequests service.
pub struct PullRequestsAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> PullRequestsAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// open (request/response).
    pub async fn open(&self, req: OpenPrRequest) -> Result<PullRequest, ClientError> {
        let csil_req = match encode_open_pr_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "open", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "open",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pull_request(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// get (request/response).
    pub async fn get(&self, req: PrRef) -> Result<PullRequest, ClientError> {
        let csil_req = match encode_pr_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "get", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "get",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pull_request(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list (request/response).
    pub async fn list(&self, req: ListPrRequest) -> Result<PrPage, ClientError> {
        let csil_req = match encode_list_pr_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "list", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "list",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pr_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// review (request/response).
    pub async fn review(&self, req: ReviewRequest) -> Result<Review, ClientError> {
        let csil_req = match encode_review_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "review", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "review",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_review(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// comment (request/response).
    pub async fn comment(&self, req: CommentRequest) -> Result<Comment, ClientError> {
        let csil_req = match encode_comment_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "comment", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "comment",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_comment(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// merge (request/response).
    pub async fn merge(&self, req: MergeRequest) -> Result<MergeResult, ClientError> {
        let csil_req = match encode_merge_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "merge", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "merge",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_merge_result(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// close (request/response).
    pub async fn close(&self, req: PrRef) -> Result<PullRequest, ClientError> {
        let csil_req = match encode_pr_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "close", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "close",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pull_request(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// reopen (request/response).
    pub async fn reopen(&self, req: PrRef) -> Result<PullRequest, ClientError> {
        let csil_req = match encode_pr_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "reopen", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "reopen",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pull_request(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// retarget (request/response).
    pub async fn retarget(&self, req: RetargetRequest) -> Result<PullRequest, ClientError> {
        let csil_req = match encode_retarget_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "retarget", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "retarget",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pull_request(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// update (request/response).
    pub async fn update(&self, req: UpdatePrRequest) -> Result<PullRequest, ClientError> {
        let csil_req = match encode_update_pr_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "update", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "update",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pull_request(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-reviews (request/response).
    pub async fn list_reviews(&self, req: PrRef) -> Result<ListReviewsResponse, ClientError> {
        let csil_req = match encode_pr_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "list-reviews", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "list-reviews",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_reviews_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-comments (request/response).
    pub async fn list_comments(&self, req: PrRef) -> Result<ListCommentsResponse, ClientError> {
        let csil_req = match encode_pr_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "list-comments", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "list-comments",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_comments_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// edit-comment (request/response).
    pub async fn edit_comment(&self, req: EditCommentRequest) -> Result<Comment, ClientError> {
        let csil_req = match encode_edit_comment_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "edit-comment", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "edit-comment",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_comment(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// delete-comment (request/response).
    pub async fn delete_comment(&self, req: DeleteCommentRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_delete_comment_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "delete-comment", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "delete-comment",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-draft (request/response).
    pub async fn set_draft(&self, req: SetDraftRequest) -> Result<PullRequest, ClientError> {
        let csil_req = match encode_set_draft_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "set-draft", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "set-draft",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pull_request(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// request-reviewers (request/response).
    pub async fn request_reviewers(
        &self,
        req: RequestReviewersRequest,
    ) -> Result<PullRequest, ClientError> {
        let csil_req = match encode_request_reviewers_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("PullRequests", "request-reviewers", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "PullRequests",
            "request-reviewers",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_pull_request(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Statuses service.
pub struct StatusesAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> StatusesAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// set (request/response).
    pub async fn set(&self, req: SetStatusRequest) -> Result<CommitStatus, ClientError> {
        let csil_req = match encode_set_status_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Statuses", "set", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Statuses",
            "set",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_commit_status(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list (request/response).
    pub async fn list(&self, req: ListStatusRequest) -> Result<ListStatusResponse, ClientError> {
        let csil_req = match encode_list_status_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Statuses", "list", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Statuses",
            "list",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_status_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Hooks service.
pub struct HooksAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> HooksAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// create-endpoint (request/response).
    pub async fn create_endpoint(
        &self,
        req: CreateEndpointRequest,
    ) -> Result<Endpoint, ClientError> {
        let csil_req = match encode_create_endpoint_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Hooks", "create-endpoint", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Hooks",
            "create-endpoint",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_endpoint(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-endpoints (request/response).
    pub async fn list_endpoints(
        &self,
        req: ListEndpointsRequest,
    ) -> Result<ListEndpointsResponse, ClientError> {
        let csil_req = match encode_list_endpoints_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Hooks", "list-endpoints", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Hooks",
            "list-endpoints",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_endpoints_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// delete-endpoint (request/response).
    pub async fn delete_endpoint(&self, req: EndpointRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_endpoint_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Hooks", "delete-endpoint", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Hooks",
            "delete-endpoint",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-deliveries (request/response).
    pub async fn list_deliveries(&self, req: DeliveryQuery) -> Result<DeliveryPage, ClientError> {
        let csil_req = match encode_delivery_query(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Hooks", "list-deliveries", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Hooks",
            "list-deliveries",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_delivery_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// redeliver (request/response).
    pub async fn redeliver(&self, req: DeliveryRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_delivery_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Hooks", "redeliver", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Hooks",
            "redeliver",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// update-endpoint (request/response).
    pub async fn update_endpoint(
        &self,
        req: UpdateEndpointRequest,
    ) -> Result<Endpoint, ClientError> {
        let csil_req = match encode_update_endpoint_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Hooks", "update-endpoint", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Hooks",
            "update-endpoint",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_endpoint(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Mirror service.
pub struct MirrorAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> MirrorAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// status (request/response).
    pub async fn status(&self, req: GetRepoRequest) -> Result<MirrorStatus, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "status", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "status",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_mirror_status(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-blocked (request/response).
    pub async fn list_blocked(
        &self,
        req: GetRepoRequest,
    ) -> Result<ListBlockedResponse, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "list-blocked", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "list-blocked",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_blocked_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// replay-blocked (request/response).
    pub async fn replay_blocked(&self, req: ReplayRequest) -> Result<ReplayResult, ClientError> {
        let csil_req = match encode_replay_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "replay-blocked", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "replay-blocked",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_replay_result(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-credential (request/response).
    pub async fn set_credential(
        &self,
        req: SetCredentialRequest,
    ) -> Result<Credential, ClientError> {
        let csil_req = match encode_set_credential_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "set-credential", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "set-credential",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_credential(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// reconcile (request/response).
    pub async fn reconcile(&self, req: GetRepoRequest) -> Result<ReconcileReport, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "reconcile", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "reconcile",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_reconcile_report(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// pause (request/response).
    pub async fn pause(&self, req: GetRepoRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "pause", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "pause",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// resume (request/response).
    pub async fn resume(&self, req: GetRepoRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "resume", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "resume",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Make the repository and queue its import. The answer comes before
    /// the branches are fetched; `status` reports `import_state`.
    pub async fn import_repo(&self, req: ImportRequest) -> Result<Repo, ClientError> {
        let csil_req = match encode_import_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "import-repo", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "import-repo",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// configure (request/response).
    pub async fn configure(
        &self,
        req: ConfigureMirrorRequest,
    ) -> Result<MirrorStatus, ClientError> {
        let csil_req = match encode_configure_mirror_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "configure", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "configure",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_mirror_status(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-credentials (request/response).
    pub async fn list_credentials(
        &self,
        req: ListCredentialsRequest,
    ) -> Result<ListCredentialsResponse, ClientError> {
        let csil_req = match encode_list_credentials_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "list-credentials", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "list-credentials",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_credentials_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// remove-credential (request/response).
    pub async fn remove_credential(&self, req: CredentialRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_credential_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "remove-credential", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "remove-credential",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Repositories visible under the organization's `github_owner`, with
    /// the vcsstar repository that mirrors each one when there is one.
    /// Enable one with `import-repo`.
    pub async fn list_github_repos(
        &self,
        req: ListGithubReposRequest,
    ) -> Result<GithubRepoPage, ClientError> {
        let csil_req = match encode_list_github_repos_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "list-github-repos", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "list-github-repos",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_github_repo_page(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// This node's view of GitHub availability and rate limits.
    pub async fn health(&self, req: Empty) -> Result<GithubHealth, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "health", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "health",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_github_health(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Start the history import of the repository's GitHub pull requests
    /// again from the first one. A mirrored repository imports its history
    /// by itself; this is for a repository whose import must run again.
    pub async fn backfill(&self, req: GetRepoRequest) -> Result<MirrorStatus, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "backfill", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "backfill",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_mirror_status(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Where the instance's GitHub Apps are installed, with the vcsstar
    /// organizations whose `github_owner` is each owner.
    pub async fn list_github_installations(
        &self,
        req: Empty,
    ) -> Result<GithubInstallationList, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "list-github-installations", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "list-github-installations",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_github_installation_list(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// import-all (request/response).
    pub async fn import_all(&self, req: ImportAllRequest) -> Result<ImportAllResult, ClientError> {
        let csil_req = match encode_import_all_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "import-all", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "import-all",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_import_all_result(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-schedule (request/response).
    pub async fn set_schedule(
        &self,
        req: SetMirrorScheduleRequest,
    ) -> Result<MirrorStatus, ClientError> {
        let csil_req = match encode_set_mirror_schedule_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "set-schedule", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "set-schedule",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_mirror_status(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-connections (request/response).
    pub async fn list_connections(
        &self,
        req: GetRepoRequest,
    ) -> Result<SyncConnections, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "list-connections", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "list-connections",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_sync_connections(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// connect (request/response).
    pub async fn connect(&self, req: ConnectRemoteRequest) -> Result<SyncConnection, ClientError> {
        let csil_req = match encode_connect_remote_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "connect", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "connect",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_sync_connection(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// update-connection (request/response).
    pub async fn update_connection(
        &self,
        req: UpdateConnectionRequest,
    ) -> Result<SyncConnection, ClientError> {
        let csil_req = match encode_update_connection_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "update-connection", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "update-connection",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_sync_connection(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// sync-now (request/response).
    pub async fn sync_now(&self, req: SyncConnectionRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_sync_connection_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "sync-now", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "sync-now",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// webhook-secret (request/response).
    pub async fn webhook_secret(
        &self,
        req: SyncConnectionRef,
    ) -> Result<SyncWebhookSecret, ClientError> {
        let csil_req = match encode_sync_connection_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "webhook-secret", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "webhook-secret",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_sync_webhook_secret(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// get-policy (request/response).
    pub async fn get_policy(&self, req: GetRepoRequest) -> Result<SyncPolicy, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "get-policy", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "get-policy",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_sync_policy(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-policy (request/response).
    pub async fn set_policy(&self, req: SetSyncPolicyRequest) -> Result<SyncPolicy, ClientError> {
        let csil_req = match encode_set_sync_policy_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "set-policy", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "set-policy",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_sync_policy(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-conflicts (request/response).
    pub async fn list_conflicts(&self, req: GetRepoRequest) -> Result<SyncConflicts, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "list-conflicts", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "list-conflicts",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_sync_conflicts(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// resolve-conflict (request/response).
    pub async fn resolve_conflict(
        &self,
        req: ResolveSyncConflictRequest,
    ) -> Result<Ok, ClientError> {
        let csil_req = match encode_resolve_sync_conflict_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "resolve-conflict", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "resolve-conflict",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// link-provider (request/response).
    pub async fn link_provider(
        &self,
        req: LinkProviderRequest,
    ) -> Result<ProviderLink, ClientError> {
        let csil_req = match encode_link_provider_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "link-provider", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "link-provider",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_provider_link(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-provider-links (request/response).
    pub async fn list_provider_links(&self, req: Empty) -> Result<ProviderLinks, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "list-provider-links", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "list-provider-links",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_provider_links(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// unlink-provider (request/response).
    pub async fn unlink_provider(&self, req: UnlinkProviderRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_unlink_provider_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "unlink-provider", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "unlink-provider",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-sync-records (request/response).
    pub async fn list_sync_records(
        &self,
        req: SyncRecordsRequest,
    ) -> Result<SyncRecords, ClientError> {
        let csil_req = match encode_sync_records_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Mirror", "list-sync-records", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Mirror",
            "list-sync-records",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_sync_records(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Instance service.
pub struct InstanceAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> InstanceAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Every instance role. Instance admins only.
    pub async fn list_roles(&self, req: Empty) -> Result<InstanceRoleList, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Instance", "list-roles", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Instance",
            "list-roles",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_instance_role_list(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-role (request/response).
    pub async fn set_role(
        &self,
        req: SetInstanceRoleRequest,
    ) -> Result<InstanceRoleGrant, ClientError> {
        let csil_req = match encode_set_instance_role_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Instance", "set-role", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Instance",
            "set-role",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_instance_role_grant(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// remove-role (request/response).
    pub async fn remove_role(&self, req: RemoveInstanceRoleRequest) -> Result<Ok, ClientError> {
        let csil_req = match encode_remove_instance_role_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Instance", "remove-role", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Instance",
            "remove-role",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// create-local-account (request/response).
    pub async fn create_local_account(
        &self,
        req: CreateLocalAccountRequest,
    ) -> Result<LocalAccount, ClientError> {
        let csil_req = match encode_create_local_account_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Instance", "create-local-account", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Instance",
            "create-local-account",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_local_account(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// reset-local-password (request/response).
    pub async fn reset_local_password(
        &self,
        req: ResetLocalPasswordRequest,
    ) -> Result<Ok, ClientError> {
        let csil_req = match encode_reset_local_password_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Instance", "reset-local-password", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Instance",
            "reset-local-password",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// get-audit-settings (request/response).
    pub async fn get_audit_settings(&self, req: Empty) -> Result<AuditSettings, ClientError> {
        let csil_req = match encode_empty(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Instance", "get-audit-settings", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Instance",
            "get-audit-settings",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_audit_settings(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// set-audit-settings (request/response).
    pub async fn set_audit_settings(
        &self,
        req: SetAuditSettingsRequest,
    ) -> Result<AuditSettings, ClientError> {
        let csil_req = match encode_set_audit_settings_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Instance", "set-audit-settings", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Instance",
            "set-audit-settings",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_audit_settings(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the ServiceAccounts service.
pub struct ServiceAccountsAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> ServiceAccountsAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// create (request/response).
    pub async fn create(
        &self,
        req: CreateServiceAccountRequest,
    ) -> Result<ServiceAccount, ClientError> {
        let csil_req = match encode_create_service_account_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("ServiceAccounts", "create", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "ServiceAccounts",
            "create",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_service_account(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list (request/response).
    pub async fn list(
        &self,
        req: GetOrgRequest,
    ) -> Result<ListServiceAccountsResponse, ClientError> {
        let csil_req = match encode_get_org_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("ServiceAccounts", "list", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "ServiceAccounts",
            "list",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_service_accounts_response(&csil_resp)
            .map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// Disabling refuses every token of the account; enabling lets the
    /// tokens that were not revoked work again.
    pub async fn disable(&self, req: ServiceAccountRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_service_account_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("ServiceAccounts", "disable", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "ServiceAccounts",
            "disable",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// enable (request/response).
    pub async fn enable(&self, req: ServiceAccountRef) -> Result<Ok, ClientError> {
        let csil_req = match encode_service_account_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("ServiceAccounts", "enable", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "ServiceAccounts",
            "enable",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// create-token (request/response).
    pub async fn create_token(
        &self,
        req: CreateServiceAccountTokenRequest,
    ) -> Result<ApiToken, ClientError> {
        let csil_req = match encode_create_service_account_token_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("ServiceAccounts", "create-token", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "ServiceAccounts",
            "create-token",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_api_token(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// list-tokens (request/response).
    pub async fn list_tokens(
        &self,
        req: ServiceAccountRef,
    ) -> Result<ListTokensResponse, ClientError> {
        let csil_req = match encode_service_account_ref(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("ServiceAccounts", "list-tokens", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "ServiceAccounts",
            "list-tokens",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_list_tokens_response(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// revoke-token (request/response).
    pub async fn revoke_token(
        &self,
        req: RevokeServiceAccountTokenRequest,
    ) -> Result<Ok, ClientError> {
        let csil_req = match encode_revoke_service_account_token_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("ServiceAccounts", "revoke-token", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "ServiceAccounts",
            "revoke-token",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_ok(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the Federation service.
pub struct FederationAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> FederationAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// handshake (request/response).
    pub async fn handshake(&self, req: FedHello) -> Result<FedHelloAck, ClientError> {
        let csil_req = match encode_fed_hello(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Federation", "handshake", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Federation",
            "handshake",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_fed_hello_ack(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// verify-head (request/response).
    pub async fn verify_head(&self, req: VerifyHeadRequest) -> Result<HeadInfo, ClientError> {
        let csil_req = match encode_verify_head_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Federation", "verify-head", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Federation",
            "verify-head",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_head_info(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// head-info (request/response).
    pub async fn head_info(&self, req: HeadQuery) -> Result<HeadInfo, ClientError> {
        let csil_req = match encode_head_query(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Federation", "head-info", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Federation",
            "head-info",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_head_info(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }

    /// repo-info (request/response).
    pub async fn repo_info(&self, req: GetRepoRequest) -> Result<Repo, ClientError> {
        let csil_req = match encode_get_repo_request(&req) {
            Ok(csil_bytes) => csil_bytes,
            Err(e) => return Err(ClientError::Encode(e.to_string())),
        };
        let csil_reply = self
            .transport
            .call_reply("Federation", "repo-info", &csil_req)
            .await?;
        let csil_resp = super::client::resolve_rpc_reply(
            "Federation",
            "repo-info",
            csil_reply.variant.as_deref(),
            csil_reply.payload,
        )?;
        decode_repo(&csil_resp).map_err(|e| ClientError::Decode(e.to_string()))
    }
}

/// Typed client for the EventStream service.
pub struct EventStreamAsyncClient<T: AsyncTransport> {
    #[allow(dead_code)]
    transport: T,
}

impl<T: AsyncTransport> EventStreamAsyncClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    // channel operation `subscribe` is not part of the RPC client
}
