#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Disconnected,
    BleConnected,
    Authenticated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSession {
    state: SessionState,
    listening_module: Option<String>,
}

impl Default for ClientSession {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientSession {
    pub fn new() -> Self {
        Self {
            state: SessionState::Disconnected,
            listening_module: None,
        }
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn listening_module(&self) -> Option<&str> {
        self.listening_module.as_deref()
    }

    pub fn on_ble_connected(&mut self) {
        self.state = SessionState::BleConnected;
        self.listening_module = None;
    }

    pub fn on_authenticated(&mut self) {
        if self.state == SessionState::BleConnected {
            self.state = SessionState::Authenticated;
        }
    }

    pub fn set_listening_module(&mut self, module_id: Option<&str>) -> bool {
        if self.state != SessionState::Authenticated {
            return false;
        }
        self.listening_module = module_id.map(str::to_owned);
        true
    }

    pub fn on_disconnected(&mut self) {
        self.state = SessionState::Disconnected;
        self.listening_module = None;
    }

    pub fn can_send_canopus(&self) -> bool {
        self.state == SessionState::Authenticated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listener_is_bound_to_authenticated_session() {
        let mut session = ClientSession::new();
        assert!(!session.set_listening_module(Some("kairo_probe")));

        session.on_ble_connected();
        session.on_authenticated();
        assert!(session.can_send_canopus());
        assert!(session.set_listening_module(Some("kairo_probe")));
        assert_eq!(session.listening_module(), Some("kairo_probe"));

        session.on_disconnected();
        assert_eq!(session.listening_module(), None);
        assert!(!session.can_send_canopus());
    }
}
