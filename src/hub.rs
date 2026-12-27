//! État de signalisation indépendant des WebSockets. L'identifiant distingue
//! deux connexions successives d'un même appareil.
use subtle::ConstantTimeEq;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Mac,
    Phone,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Connection {
    pub role: Role,
    pub id: u64,
}

struct Peer<T> {
    id: u64,
    target: T,
}

pub struct Hub<T> {
    token: String,
    mac: Option<Peer<T>>,
    phone: Option<Peer<T>>,
}

impl<T> Default for Hub<T> {
    fn default() -> Self {
        Self {
            token: String::new(),
            mac: None,
            phone: None,
        }
    }
}

impl<T> Hub<T> {
    pub fn accepts(&self, token: &str) -> bool {
        self.mac.is_some() && bool::from(token.as_bytes().ct_eq(self.token.as_bytes()))
    }

    pub fn host(&self) -> Option<&T> {
        self.mac.as_ref().map(|p| &p.target)
    }

    pub fn connect(&mut self, who: Connection, token: &str, target: T) -> bool {
        let peer = Peer { id: who.id, target };
        match who.role {
            Role::Mac => {
                self.phone = None;
                self.mac = Some(peer);
                self.token = token.to_owned();
            }
            Role::Phone if self.accepts(token) => self.phone = Some(peer),
            Role::Phone => return false,
        }
        true
    }

    fn current(&self, who: Connection) -> bool {
        let slot = match who.role {
            Role::Mac => &self.mac,
            Role::Phone => &self.phone,
        };
        slot.as_ref().is_some_and(|p| p.id == who.id)
    }

    // Distingue une connexion remplacée d'un destinataire absent.
    pub fn route(&self, who: Connection) -> Result<Option<&T>, ()> {
        if !self.current(who) {
            return Err(());
        }
        Ok(match who.role {
            Role::Mac => self.phone.as_ref().map(|p| &p.target),
            Role::Phone => self.host(),
        })
    }

    /// Renvoie le Mac à prévenir, uniquement pour le téléphone actif.
    pub fn disconnect(&mut self, who: Connection) -> Option<&T> {
        if !self.current(who) {
            return None;
        }
        match who.role {
            Role::Mac => {
                *self = Self::default();
                None
            }
            Role::Phone => {
                self.phone = None;
                self.host()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAC: Connection = Connection {
        role: Role::Mac,
        id: 1,
    };
    const PHONE: Connection = Connection {
        role: Role::Phone,
        id: 2,
    };
    #[test]
    fn only_the_current_phone_can_route_or_notify() {
        let mut h = Hub::default();
        assert!(!h.connect(PHONE, "a", "avant"));
        assert!(h.connect(MAC, "a", "mac"));
        assert_eq!(h.route(MAC), Ok(None));
        assert!(h.connect(PHONE, "a", "ancien"));
        assert!(!h.connect(Connection { id: 3, ..PHONE }, "b", "refus"));
        assert_eq!(h.route(MAC), Ok(Some(&"ancien")));
        let replacement = Connection { id: 4, ..PHONE };
        assert!(h.connect(replacement, "a", "actif"));
        assert!(h.route(PHONE).is_err());
        assert_eq!(h.disconnect(PHONE), None);
        assert_eq!(h.route(MAC), Ok(Some(&"actif")));
        assert_eq!(h.route(replacement), Ok(Some(&"mac")));
        assert_eq!(h.disconnect(replacement), Some(&"mac"));
        assert_eq!(h.disconnect(replacement), None);
        assert_eq!(h.route(MAC), Ok(None));
    }
    #[test]
    fn replacing_host_invalidates_pending_upgrades_and_old_disconnects() {
        let mut h = Hub::default();
        assert!(h.connect(MAC, "a", 1));
        assert!(h.connect(PHONE, "a", 2));
        let next = Connection { id: 3, ..MAC };
        assert!(h.connect(next, "b", 3));
        assert!(!h.accepts("a"));
        assert!(!h.connect(PHONE, "a", 4));
        assert!(h.route(PHONE).is_err());
        assert!(h.route(MAC).is_err());
        assert_eq!(h.disconnect(MAC), None);
        assert!(h.connect(PHONE, "b", 5));
        assert_eq!(h.route(next), Ok(Some(&5)));
        h.disconnect(next);
        assert!(!h.accepts("b"));
        assert!(h.route(PHONE).is_err());
    }
}
