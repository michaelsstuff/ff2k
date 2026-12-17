use crate::config::AppConfig;
use anyhow::{anyhow, Context};
use lettre::{
    message::{Mailbox, MultiPart, SinglePart},
    transport::smtp::authentication::Credentials,
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "email_type", rename_all = "snake_case")]
pub enum TransactionalEmailKind {
    VerifyEmail {
        username: String,
        verify_url: String,
    },
    ResetPassword {
        username: String,
        reset_url: String,
    },
    VerifyEmailChange {
        username: String,
        new_email: String,
        verify_url: String,
    },
}

impl TransactionalEmailKind {
    pub fn label(&self) -> &'static str {
        match self {
            TransactionalEmailKind::VerifyEmail { .. } => "verify_email",
            TransactionalEmailKind::ResetPassword { .. } => "reset_password",
            TransactionalEmailKind::VerifyEmailChange { .. } => "verify_email_change",
        }
    }

    pub fn render(&self) -> (String, String, String) {
        match self {
            TransactionalEmailKind::VerifyEmail {
                username,
                verify_url,
            } => {
                let subject = "Verify your FF2K email address".to_string();
                let safe_user = escape_html(username);
                let safe_url = escape_html(verify_url);
                let text = format!(
                    "Hi {username},\n\n\
                     Welcome to FF2K! Please confirm your email address to activate your account:\n\n\
                     {verify_url}\n\n\
                     This link expires in 24 hours.\n\n\
                     If you did not create an FF2K account, you can safely ignore this email.\n"
                );
                let html = wrap_html_email(
                    "Verify your email address",
                    &format!(
                        "<p>Hi <strong>{safe_user}</strong>,</p>\
                         <p>Welcome to FF2K! Please confirm your email address to activate your account and sign in:</p>\
                         <p style=\"margin:24px 0;\"><a href=\"{safe_url}\" style=\"display:inline-block;padding:12px 22px;background:#6366f1;color:#ffffff;text-decoration:none;border-radius:6px;font-weight:600;\">Verify Email Address</a></p>\
                         <p style=\"font-size:13px;color:#64748b;\">Or paste this link into your browser:<br><a href=\"{safe_url}\">{safe_url}</a></p>\
                         <p style=\"font-size:13px;color:#64748b;\">This link expires in 24 hours. If you did not create an FF2K account, you can safely ignore this message.</p>"
                    ),
                );
                (subject, text, html)
            }
            TransactionalEmailKind::ResetPassword {
                username,
                reset_url,
            } => {
                let subject = "Reset your FF2K password".to_string();
                let safe_user = escape_html(username);
                let safe_url = escape_html(reset_url);
                let text = format!(
                    "Hi {username},\n\n\
                     We received a request to reset the password for your FF2K account.\n\n\
                     Choose a new password here:\n\
                     {reset_url}\n\n\
                     This link expires in 1 hour and can only be used once. Resetting your password will sign out all active sessions.\n\n\
                     If you did not request a password reset, you can safely ignore this email — your password has not changed.\n"
                );
                let html = wrap_html_email(
                    "Reset your password",
                    &format!(
                        "<p>Hi <strong>{safe_user}</strong>,</p>\
                         <p>We received a request to reset the password for your FF2K account.</p>\
                         <p style=\"margin:24px 0;\"><a href=\"{safe_url}\" style=\"display:inline-block;padding:12px 22px;background:#6366f1;color:#ffffff;text-decoration:none;border-radius:6px;font-weight:600;\">Reset Password</a></p>\
                         <p style=\"font-size:13px;color:#64748b;\">Or paste this link into your browser:<br><a href=\"{safe_url}\">{safe_url}</a></p>\
                         <p style=\"font-size:13px;color:#64748b;\">This single-use link expires in 1 hour and will sign out all active sessions. If you did not request this, you can safely ignore this email.</p>"
                    ),
                );
                (subject, text, html)
            }
            TransactionalEmailKind::VerifyEmailChange {
                username,
                new_email,
                verify_url,
            } => {
                let subject = "Confirm your new FF2K email address".to_string();
                let safe_user = escape_html(username);
                let safe_email = escape_html(new_email);
                let safe_url = escape_html(verify_url);
                let text = format!(
                    "Hi {username},\n\n\
                     You requested to change the email address on your FF2K account to {new_email}.\n\n\
                     Confirm this change here:\n\
                     {verify_url}\n\n\
                     This link expires in 24 hours. Your current email address will remain unchanged until you confirm.\n"
                );
                let html = wrap_html_email(
                    "Confirm your new email address",
                    &format!(
                        "<p>Hi <strong>{safe_user}</strong>,</p>\
                         <p>You requested to change your FF2K account email address to <strong>{safe_email}</strong>.</p>\
                         <p style=\"margin:24px 0;\"><a href=\"{safe_url}\" style=\"display:inline-block;padding:12px 22px;background:#6366f1;color:#ffffff;text-decoration:none;border-radius:6px;font-weight:600;\">Confirm New Email</a></p>\
                         <p style=\"font-size:13px;color:#64748b;\">Or paste this link into your browser:<br><a href=\"{safe_url}\">{safe_url}</a></p>\
                         <p style=\"font-size:13px;color:#64748b;\">This link expires in 24 hours. If you did not request this change, you can ignore this email.</p>"
                    ),
                );
                (subject, text, html)
            }
        }
    }
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn wrap_html_email(heading: &str, body_html: &str) -> String {
    let safe_heading = escape_html(heading);
    format!(
        "<!DOCTYPE html>\
         <html lang=\"en\"><head><meta charset=\"utf-8\"><title>{safe_heading}</title></head>\
         <body style=\"margin:0;padding:24px;background:#f8fafc;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;color:#0f172a;line-height:1.6;\">\
         <div style=\"max-width:560px;margin:0 auto;background:#ffffff;border:1px solid #e2e8f0;border-radius:10px;padding:28px;\">\
         <h2 style=\"margin-top:0;color:#4f46e5;\">{safe_heading}</h2>\
         {body_html}\
         <hr style=\"border:none;border-top:1px solid #e2e8f0;margin:24px 0;\">\
         <p style=\"font-size:12px;color:#94a3b8;margin:0;\">FF2K — Fanfiction Platform</p>\
         </div></body></html>"
    )
}

fn redact_email_domain(email: &str) -> &str {
    email
        .rsplit_once('@')
        .map(|(_, domain)| domain)
        .unwrap_or("unknown")
}

/// Sends a transactional email via the configured external SMTP relay.
///
/// When `SMTP_HOST` is unset/empty, runs in non-fatal log-only mode so local
/// development without an SMTP server and CI tests do not fail.
pub async fn send_transactional_email(
    config: &AppConfig,
    to_email: &str,
    kind: &TransactionalEmailKind,
) -> anyhow::Result<()> {
    let (subject, text_body, html_body) = kind.render();
    let Some(smtp_host) = config.smtp_host.as_deref() else {
        if !config.is_https() {
            let dev_url = match kind {
                TransactionalEmailKind::VerifyEmail { verify_url, .. } => verify_url.as_str(),
                TransactionalEmailKind::ResetPassword { reset_url, .. } => reset_url.as_str(),
                TransactionalEmailKind::VerifyEmailChange { verify_url, .. } => verify_url.as_str(),
            };
            tracing::info!(
                email_type = kind.label(),
                recipient_domain = redact_email_domain(to_email),
                action_url = dev_url,
                "SMTP_HOST is not configured; logging transactional email action URL (local dev fallback)"
            );
        } else {
            tracing::warn!(
                email_type = kind.label(),
                recipient_domain = redact_email_domain(to_email),
                "SMTP_HOST is not configured in HTTPS environment; transactional email was not sent"
            );
        }
        return Ok(());
    };

    let from_mailbox = Mailbox::new(
        Some(config.smtp_from_name.clone()),
        config
            .smtp_from_email
            .parse()
            .with_context(|| format!("Invalid SMTP_FROM_EMAIL '{}'", config.smtp_from_email))?,
    );
    let to_mailbox: Mailbox = to_email
        .parse()
        .map_err(|e| anyhow!("Invalid recipient email address: {}", e))?;

    let mut builder = Message::builder()
        .from(from_mailbox)
        .to(to_mailbox)
        .subject(subject);

    if let Some(reply_to) = config.smtp_reply_to.as_deref() {
        let reply_mailbox: Mailbox = reply_to
            .parse()
            .with_context(|| format!("Invalid SMTP_REPLY_TO '{}'", reply_to))?;
        builder = builder.reply_to(reply_mailbox);
    }

    let message = builder
        .multipart(
            MultiPart::alternative()
                .singlepart(SinglePart::plain(text_body))
                .singlepart(SinglePart::html(html_body)),
        )
        .context("Failed to build multipart email message")?;

    let timeout = Duration::from_millis(config.smtp_timeout_ms);
    let mut transport_builder = match config.smtp_tls_mode.as_str() {
        "smtps" | "tls" | "implicit" => AsyncSmtpTransport::<Tokio1Executor>::relay(smtp_host)
            .with_context(|| format!("Failed to initialize SMTPS transport for '{}'", smtp_host))?
            .port(config.smtp_port)
            .timeout(Some(timeout)),
        "none" | "plain" => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(smtp_host)
            .port(config.smtp_port)
            .timeout(Some(timeout)),
        _ => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(smtp_host)
            .with_context(|| {
                format!(
                    "Failed to initialize STARTTLS transport for '{}'",
                    smtp_host
                )
            })?
            .port(config.smtp_port)
            .timeout(Some(timeout)),
    };

    if let (Some(username), Some(password)) = (
        config.smtp_username.as_deref(),
        config.smtp_password.as_deref(),
    ) {
        transport_builder = transport_builder
            .credentials(Credentials::new(username.to_string(), password.to_string()));
    }

    let mailer = transport_builder.build();
    mailer.send(message).await.with_context(|| {
        format!(
            "SMTP delivery failed via {}:{}",
            smtp_host, config.smtp_port
        )
    })?;

    tracing::info!(
        email_type = kind.label(),
        recipient_domain = redact_email_domain(to_email),
        smtp_host = smtp_host,
        smtp_port = config.smtp_port,
        "Transactional email delivered via SMTP relay"
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_verify_email_escapes_html() {
        let kind = TransactionalEmailKind::VerifyEmail {
            username: "alice<script>".to_string(),
            verify_url: "https://test.ff2k.net/verify-email?token=abc&x=1".to_string(),
        };
        let (subject, text, html) = kind.render();
        assert!(subject.contains("Verify"));
        assert!(text.contains("alice<script>"));
        assert!(text.contains("https://test.ff2k.net/verify-email?token=abc&x=1"));
        assert!(html.contains("alice&lt;script&gt;"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("token=abc&amp;x=1"));
    }

    #[test]
    fn test_render_reset_and_email_change() {
        let reset = TransactionalEmailKind::ResetPassword {
            username: "bob".to_string(),
            reset_url: "https://test.ff2k.net/reset-password?token=xyz".to_string(),
        };
        let (subj, text, html) = reset.render();
        assert!(subj.contains("Reset"));
        assert!(text.contains("1 hour"));
        assert!(html.contains("Reset Password"));

        let change = TransactionalEmailKind::VerifyEmailChange {
            username: "bob".to_string(),
            new_email: "new@example.com".to_string(),
            verify_url: "https://test.ff2k.net/verify-email?token=chg".to_string(),
        };
        let (subj2, text2, html2) = change.render();
        assert!(subj2.contains("Confirm"));
        assert!(text2.contains("new@example.com"));
        assert!(html2.contains("new@example.com"));
    }

    #[tokio::test]
    async fn test_send_transactional_email_noop_when_smtp_host_unset() {
        let config = AppConfig {
            smtp_host: None,
            ..AppConfig::default()
        };
        let res = send_transactional_email(
            &config,
            "reader@example.com",
            &TransactionalEmailKind::VerifyEmail {
                username: "reader".to_string(),
                verify_url: "http://localhost:3000/verify-email?token=test".to_string(),
            },
        )
        .await;
        assert!(res.is_ok());
    }
}
