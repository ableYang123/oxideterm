// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Answers the login prompts a bastion appliance prints inside an already
//! established SSH shell channel.
//!
//! Such appliances complete the SSH handshake with their own credentials and
//! then ask for the target account on the terminal itself. The exchange has
//! two password phases: the appliance validates the account against its own
//! portal first, and the target device asks for the credential again once the
//! appliance opens the session. Because the exchange happens after
//! `request_shell` succeeds it is no longer part of the SSH authentication
//! protocol, so the prompts arrive as ordinary terminal output and have to be
//! answered by writing back into the channel.

use zeroize::Zeroizing;

/// Upper bound for the retained prompt tail. Longest supported prompt suffix
/// plus surrounding noise stays far below this.
const PROMPT_TAIL_LIMIT: usize = 64;

/// How long the scanner keeps looking for the first prompt. A bastion that
/// never asks must not keep the credentials armed forever.
const PROMPT_ARM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Terminal suffixes that request the target account.
const USERNAME_PROMPTS: [&[u8]; 3] = [b"login:", b"username:", b"user:"];

/// Terminal suffixes that request a password.
const PASSWORD_PROMPTS: [&[u8]; 2] = [b"password:", b"passcode:"];

/// Terminal suffixes that ask whether the appliance may keep the secret.
///
/// The appliance prints this between its own portal and the target device,
/// and waits for an answer before it opens the target session. Answering "n"
/// keeps the secret out of the appliance's cache, so a later session repeats
/// the exchange rather than reusing a cached secret.
const REMEMBER_PROMPTS: [&[u8]; 3] = [b"[y/n]", b"remember password?", b"remember?"];

/// The answer that declines the appliance's offer to keep the secret.
const DECLINE_REMEMBER: &[u8] = b"n";

/// How many account prompts a single exchange may print.
///
/// The account does not change between authentication phases, so the appliance
/// asks for it at most once.
const MAX_USERNAME_ANSWERS: usize = 1;

/// How many password prompts a single exchange may print.
///
/// The appliance asks once for its own portal and once for the target device.
/// The budget is bounded so a rejected secret cannot make the client resend it
/// forever.
const MAX_PASSWORD_ANSWERS: usize = 3;

/// Credentials the bastion asks for after the SSH handshake completed.
///
/// The appliance validates the account against its own portal before it opens
/// the target device, so the first password prompt expects the appliance's
/// secret and the second one expects the target's.
#[derive(Clone, Eq, PartialEq)]
pub struct ShellLoginCredentials {
    pub username: String,
    /// The appliance's own password, answered to the first password prompt.
    pub appliance_password: zeroize::Zeroizing<String>,
    /// The target account's password, answered to the later prompt.
    pub password: zeroize::Zeroizing<String>,
}

impl std::fmt::Debug for ShellLoginCredentials {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The secrets must never reach a log line or a diagnostic dump.
        formatter
            .debug_struct("ShellLoginCredentials")
            .field("username", &self.username)
            .field("appliance_password", &"[redacted]")
            .field("password", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ShellLoginStage {
    /// Waiting for the account prompt.
    Username,
    /// The account is known; waiting for a password prompt.
    Password,
    /// The account was answered but no password prompt followed yet.
    AwaitingPassword,
    /// The appliance asked whether it may keep the secret.
    Remember,
    Done,
}

/// Detects the bastion prompts in the shell output and produces the replies.
pub(super) struct ShellLoginAutomation {
    username: Zeroizing<Vec<u8>>,
    appliance_password: Zeroizing<Vec<u8>>,
    password: Zeroizing<Vec<u8>>,
    stage: ShellLoginStage,
    username_answers: usize,
    password_answers: usize,
    prompt_tail: Vec<u8>,
    armed_at: std::time::Instant,
}

impl ShellLoginAutomation {
    pub(super) fn new(credentials: ShellLoginCredentials) -> Self {
        Self {
            username: Zeroizing::new(credentials.username.into_bytes()),
            appliance_password: Zeroizing::new(credentials.appliance_password.as_bytes().to_vec()),
            password: Zeroizing::new(credentials.password.as_bytes().to_vec()),
            stage: ShellLoginStage::Username,
            username_answers: 0,
            password_answers: 0,
            prompt_tail: Vec::with_capacity(PROMPT_TAIL_LIMIT),
            armed_at: std::time::Instant::now(),
        }
    }

    /// Returns the reply to write back into the channel, if the output ended
    /// with a prompt the current stage is waiting for.
    pub(super) fn observe(&mut self, bytes: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        if self.stage == ShellLoginStage::Done {
            return None;
        }
        // A bastion that never prompts must not hold the credentials armed.
        if self.armed_at.elapsed() > PROMPT_ARM_TIMEOUT {
            self.stage = ShellLoginStage::Done;
            return None;
        }

        for byte in bytes {
            match byte {
                b'\r' | b'\n' => self.prompt_tail.clear(),
                0x08 | 0x7f => {
                    self.prompt_tail.pop();
                }
                byte if byte.is_ascii_graphic() || *byte == b' ' => {
                    if self.prompt_tail.len() == PROMPT_TAIL_LIMIT {
                        self.prompt_tail.remove(0);
                    }
                    self.prompt_tail.push(byte.to_ascii_lowercase());
                }
                _ => {}
            }
        }

        let prompt = self
            .prompt_tail
            .strip_suffix(b" ")
            .unwrap_or(&self.prompt_tail);
        let wants_username = self.stage == ShellLoginStage::Username
            && USERNAME_PROMPTS
                .iter()
                .any(|suffix| prompt.ends_with(suffix));
        // The appliance may skip its offer to keep the secret, so the target
        // device's password prompt is accepted in the same stage.
        let wants_password = matches!(
            self.stage,
            ShellLoginStage::Password
                | ShellLoginStage::AwaitingPassword
                | ShellLoginStage::Remember
        ) && PASSWORD_PROMPTS
            .iter()
            .any(|suffix| prompt.ends_with(suffix));

        if wants_username && self.username_answers < MAX_USERNAME_ANSWERS {
            self.username_answers += 1;
            self.stage = ShellLoginStage::AwaitingPassword;
            self.prompt_tail.clear();
            return Some(login_line(&self.username));
        }
        if wants_password && self.password_answers < MAX_PASSWORD_ANSWERS {
            self.password_answers += 1;
            // The appliance validates the account against its own portal first,
            // so the first password prompt expects the appliance's secret and
            // the target device asks again afterwards.
            let secret = if self.password_answers == 1 {
                &self.appliance_password
            } else {
                &self.password
            };
            // After its own secret the appliance may ask whether it may keep
            // it before it opens the target session.
            self.stage = if self.password_answers == 1 {
                ShellLoginStage::Remember
            } else {
                ShellLoginStage::Password
            };
            self.prompt_tail.clear();
            return Some(login_line(secret));
        }
        // The appliance asks whether it may keep the secret before it opens
        // the target session. It waits for an answer, so declining keeps the
        // exchange moving and leaves no secret in the appliance's cache.
        if self.stage == ShellLoginStage::Remember
            && REMEMBER_PROMPTS
                .iter()
                .any(|suffix| prompt.ends_with(suffix))
        {
            self.stage = ShellLoginStage::Password;
            self.prompt_tail.clear();
            return Some(login_line(DECLINE_REMEMBER));
        }
        None
    }

    /// Whether the exchange finished and the credentials can be released.
    ///
    /// The appliance authenticates in two phases, so the responder stays armed
    /// until the answer budget is spent or the arm timeout expires.
    pub(super) fn complete(&self) -> bool {
        self.stage == ShellLoginStage::Done || self.password_answers >= MAX_PASSWORD_ANSWERS
    }
}

/// Builds the bytes to send for one prompt answer.
fn login_line(value: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut line = Zeroizing::new(Vec::with_capacity(value.len() + 2));
    line.extend_from_slice(value);
    line.extend_from_slice(b"\r\n");
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn automation() -> ShellLoginAutomation {
        ShellLoginAutomation::new(ShellLoginCredentials {
            username: "root".to_string(),
            appliance_password: zeroize::Zeroizing::new("appliance-secret".to_string()),
            password: zeroize::Zeroizing::new("target-secret".to_string()),
        })
    }

    #[test]
    fn answers_the_account_then_the_appliance_password() {
        let mut automation = automation();

        let username = automation
            .observe(b"Welcome\r\nLogin: ")
            .expect("login prompt");
        assert_eq!(username.as_slice(), b"root\r\n");
        assert!(!automation.complete());

        // The first password prompt validates the account against the
        // appliance's own portal.
        let password = automation.observe(b"Password: ").expect("password prompt");
        assert_eq!(password.as_slice(), b"appliance-secret\r\n");
        assert!(!automation.complete());
    }

    #[test]
    fn answers_the_second_password_prompt_of_the_two_phase_exchange() {
        let mut automation = automation();

        // The appliance validates the account against its own portal and then
        // opens the target device, which asks for the target credential again.
        automation.observe(b"Login: ").expect("login prompt");
        automation
            .observe(b"Password: ")
            .expect("portal password prompt");
        let password = automation
            .observe(b"Prepare to login to the target device, Please wait a second.\r\nPassword: ")
            .expect("target password prompt");
        assert_eq!(password.as_slice(), b"target-secret\r\n");
    }

    #[test]
    fn declines_the_appliances_offer_to_keep_the_secret() {
        // Some appliances ask whether they may keep the secret before they
        // open the target session, and wait for an answer. Declining keeps the
        // exchange moving and leaves no secret in the appliance's cache.
        let mut automation = automation();

        automation.observe(b"Login: ").expect("login prompt");
        let password = automation
            .observe(b"Password: ")
            .expect("portal password prompt");
        assert_eq!(password.as_slice(), b"appliance-secret\r\n");

        let answer = automation
            .observe(b"Remember password?[Y/n] ")
            .expect("remember prompt");
        assert_eq!(answer.as_slice(), b"n\r\n");

        // The target device still asks for its own credential afterwards.
        let password = automation
            .observe(b"Prepare to login to the target device, Please wait a second.\r\nPassword: ")
            .expect("target password prompt");
        assert_eq!(password.as_slice(), b"target-secret\r\n");
    }

    #[test]
    fn answers_the_target_password_after_the_appliance_skips_its_remember_question() {
        // An appliance that remembers the secret skips the question and goes
        // straight to the target device. The target prompt must still be
        // answered with the target's own credential.
        let mut automation = automation();

        automation.observe(b"Login: ").expect("login prompt");
        let password = automation
            .observe(b"Password: ")
            .expect("portal password prompt");
        assert_eq!(password.as_slice(), b"appliance-secret\r\n");

        let password = automation
            .observe(b"Prepare to login to the target device, Please wait a second.\r\nPassword: ")
            .expect("target password prompt");
        assert_eq!(password.as_slice(), b"target-secret\r\n");
    }

    #[test]
    fn answers_the_target_password_when_the_prompt_follows_a_blank_line() {
        // The appliance prints the target prompt on its own line, so the
        // prompt tail starts fresh after the line break.
        let mut automation = automation();

        automation.observe(b"Login: ").expect("login prompt");
        automation
            .observe(b"Password: ")
            .expect("portal password prompt");
        let password = automation
            .observe(
                b"Prepare to login to the target device, Please wait a second.\r\n\r\nPassword: ",
            )
            .expect("target password prompt");
        assert_eq!(password.as_slice(), b"target-secret\r\n");
    }

    #[test]
    fn stops_answering_after_the_password_budget_is_spent() {
        let mut automation = automation();

        automation.observe(b"Login: ").expect("login prompt");
        for _ in 0..MAX_PASSWORD_ANSWERS {
            assert!(automation.observe(b"Password: ").is_some());
        }
        assert!(automation.complete());
        // A rejected credential must not be resent forever.
        assert!(automation.observe(b"Password: ").is_none());
    }

    #[test]
    fn does_not_answer_the_account_prompt_a_second_time() {
        let mut automation = automation();

        automation.observe(b"Login: ").expect("login prompt");
        // The echoed account must not trigger a second answer.
        assert!(automation.observe(b"root\r\nLogin: root\r\n").is_none());
    }

    #[test]
    fn detects_a_prompt_split_across_output_chunks() {
        let mut automation = automation();

        assert!(automation.observe(b"Login").is_none());
        assert!(automation.observe(b": ").is_some());
    }

    #[test]
    fn ignores_prompts_that_belong_to_a_later_stage() {
        let mut automation = automation();

        // A password prompt before the account prompt must not be answered.
        assert!(automation.observe(b"Password: ").is_none());
        assert!(automation.observe(b"Login: ").is_some());
    }

    #[test]
    fn stops_answering_once_the_exchange_completed() {
        let mut automation = automation();

        automation.observe(b"Login: ");
        for _ in 0..MAX_PASSWORD_ANSWERS {
            automation.observe(b"Password: ");
        }
        assert!(automation.complete());
        assert!(automation.observe(b"Login: ").is_none());
    }

    #[test]
    fn ignores_a_prompt_that_was_already_answered() {
        let mut automation = automation();

        // The appliance echoes the answered account before asking for the
        // password, so the echoed text must not be answered a second time.
        let username = automation.observe(b"Login: ").expect("login prompt");
        assert_eq!(username.as_slice(), b"root\r\n");
        assert!(automation.observe(b"root\r\nLogin: root\r\n").is_none());
    }

    #[test]
    fn answers_the_password_prompt_that_follows_an_echoed_account() {
        let mut automation = automation();

        // Exact byte stream the appliance produces for the account prompt.
        automation.observe(b"Login: ");
        let password = automation
            .observe(b"root\r\n\r\r\nLogin: root\r\nPassword: ")
            .expect("password prompt after the echoed account");
        assert_eq!(password.as_slice(), b"appliance-secret\r\n");
    }

    #[test]
    fn debug_output_does_not_disclose_the_passwords() {
        let credentials = ShellLoginCredentials {
            username: "root".to_string(),
            appliance_password: zeroize::Zeroizing::new("appliance-secret".to_string()),
            password: zeroize::Zeroizing::new("target-secret".to_string()),
        };
        let rendered = format!("{credentials:?}");
        assert!(!rendered.contains("target-secret"), "{rendered}");
        assert!(!rendered.contains("appliance-secret"), "{rendered}");
    }
}
