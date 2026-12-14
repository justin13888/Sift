# Connecting your accounts

This page covers what you need before Sift can add an account, and where to find it, for each kind of
account the alpha supports:

| Account | What you need | Set up in the build? |
|---|---|---|
| [A JMAP server](#a-jmap-server-stalwart) (such as Stalwart) | The server's address, your user name, and an app password | No |
| [Gmail](#gmail) | A Google OAuth client ID, with your address added as a test user | Yes: `shells/macos/oauth-client.gmail.txt` |
| [Microsoft (Outlook.com, Microsoft 365)](#microsoft-outlookcom-and-microsoft-365) | An Entra application (client) ID, and for a work or school mailbox, the organisation's consent | Yes: `shells/macos/oauth-client.graph.txt` |

Whichever you add, two things hold:

- **New accounts start read-only** ([D-110](docs/mail/mutations.md)). Archiving, moving and the rest
  are queued but not sent to the server until you tick **Sift may change this mailbox** in the
  **Runtime** window (turn Runtime on in Settings first) and press **Send Queued Changes**.
- **Sift can never send mail.** It has no code that sends. Microsoft and JMAP sign-ins grant no
  permission to send. Gmail's narrowest triage scope is described by Google as including sending,
  but Sift never uses it to send.

## A JMAP server (Stalwart)

A JMAP account needs no OAuth client and nothing set up in the build. Choose **Connect a JMAP
Server…** in the add-account window. It asks for three things:

| Field | What to enter | Where to find it |
|---|---|---|
| Server address | The HTTPS address of the server, such as `https://mail.example.com` | The address you open Stalwart's web interface at, without the path. Sift finds the JMAP session at `/.well-known/jmap` on that address |
| User name | The name you sign in to the server with | The same login you use for Stalwart's web interface or another mail client |
| Password | An **app password**, if your server issues them | Stalwart issues them from your account's own settings in its web interface. An app password can be revoked without changing your main password |

Before adding the account, check that the server is reachable with a certificate macOS trusts:

```
curl -sI https://mail.example.com/.well-known/jmap
```

You should get a redirect or a `401`. A certificate error means Sift will refuse the server too,
because it connects over **HTTPS only**, with a certificate macOS trusts.

What Sift does with these:

- **It asks the server before adding anything.** *Add Account* fetches the JMAP session as you,
  and the window waits for the answer. If the name doesn't resolve, nothing answers, the
  certificate isn't trusted, the address isn't a JMAP server, or the password is refused, the
  window stays open and says which. Nothing is saved, and the password isn't stored. When the
  server accepts, the window shows the mailbox it added.
- A server on your own network or VPN works. That exception applies only to the address you typed;
  every address a message names is still limited to the public internet ([D-123](docs/mail/providers/jmap.md)).
- Session discovery follows a redirect only within the same origin, so the password is sent to that
  server and nowhere else. It is stored only in the Keychain ([D-88](docs/security/credentials.md)).
- If the server later refuses the password, the account shows *Needs authentication* and Sift asks
  for a new one in place.
- New mail is checked for every 60 seconds (L-30). Push isn't built yet.

## Gmail

Sift ships with **no OAuth client**, so each build needs one. Without one, the add-account window
doesn't offer Gmail and says why. A client ID isn't a secret (it's in every sign-in URL, which is
why PKCE exists), but quota, verification status and the consent screen all belong to the client.
That is why none is committed.

**1. Create the client.** In the [Google Cloud console](https://console.cloud.google.com):

1. Create a project, then enable the **Gmail API** for it.
2. Configure the OAuth consent screen as **External**, and add your own address under *Test
   users*. Until the app is verified by Google, only test users can sign in, and Google asks them
   to sign in again every 7 days.
3. Under *Credentials*, create an **OAuth client ID** with application type **iOS**, not "Desktop
   app". The Desktop type expects a `127.0.0.1` loopback redirect, and Sift never opens a
   listening socket ([NFR-24](docs/architecture/shell-boundary.md)). The iOS type is the only one
   that accepts a custom-scheme redirect.
4. For the bundle identifier, enter `net.justinchung.sift`.
5. Add the scope `https://www.googleapis.com/auth/gmail.modify`. It's the only one Sift asks for,
   and the narrowest that allows triage. The scope that allows permanent deletion also allows
   sending, which is why Sift does neither.

There is **no client secret**. If the console offered you one, you created a *Web application* or
*Desktop app* client by mistake.

**2. Point the build at it.** Copy the client ID into a file the build reads (it isn't committed):

```
echo '123456789-abcdef.apps.googleusercontent.com' > shells/macos/oauth-client.gmail.txt
mise run macos -- --run
```

(`shells/macos/oauth-client.txt`, the older name for this file, is still read when the new one is
missing.)

The build derives the callback scheme from the client ID (`com.googleusercontent.apps.123456789-abcdef`),
registers it in the app bundle, then reads the built bundle back and fails if the scheme is missing.
It prints the client, the scheme it expects, and the schemes the bundle registers. Sift checks again
at launch and won't start a sign-in its bundle can't receive the reply to.

**If it signs in but nothing syncs.** The account list says why, and the diagnostic log's sync line
carries a `provider_reason=`:

- **If Gmail shows "The server refused access — the provider's API is turned off for this app"**
  (`provider_reason=service_disabled`): the Gmail API isn't enabled in the project the client ID
  belongs to. In the Google Cloud console, open *APIs & Services → Library*, find **Gmail API**,
  and enable it. Sift tries again on its next sync; there's nothing to re-add.
- **If Gmail shows "Needs sign-in" right after you added it** (`provider_reason=scope_insufficient`):
  the box granting Gmail access was left unticked on Google's consent screen, so the sign-in worked
  but reaches no mail. Remove the account, add it again, and tick that box when Google asks.

## Microsoft (Outlook.com and Microsoft 365)

One client serves both personal Outlook.com accounts and Microsoft 365 work or school accounts.
Without one, the add-account window doesn't offer Microsoft, and `mise run release-rc` warns that the
release won't offer it.

**1. Register the application, in a directory you control.** In the [Microsoft Entra admin
center](https://entra.microsoft.com), under *App registrations*, create a **New registration**.
Sign in with your **own** Microsoft account for this, not your work or school one. The registration
belongs to you, not to the organisation whose mailbox you later read, and registering it needs no
one's permission. If the admin center says your account has no directory, signing up for a free
Azure account creates one.

- *Supported account types*: **Accounts in any organizational directory and personal Microsoft
  accounts**. Sift signs in through the `common` authority, which accepts both.
- *Redirect URI*: platform **Public client/native (mobile & desktop)**, value
  `net.justinchung.sift:/oauth2/callback`. That's Sift's own registered scheme; there's no loopback
  redirect, for the same NFR-24 reason as Gmail.
- Under *Authentication*, leave **Allow public client flows** at its default. Sift uses the
  authorization-code flow with PKCE and has no secret, so create no client secret.
- Under *API permissions*, Sift asks for the delegated Microsoft Graph permissions **Mail.ReadWrite**
  and **User.Read** (a new registration already lists User.Read), plus `offline_access` for the
  refresh token. Mail.ReadWrite covers reading, searching, moving, flagging and deleting. User.Read
  reads the mailbox's address, so Sift can warn when a mailbox is added twice. **Neither can send**,
  and Sift never asks for `Mail.Send` or `.default`.

**2. Point the build at it.** Copy the *Application (client) ID* from the registration's overview:

```
echo '00000000-0000-0000-0000-000000000000' > shells/macos/oauth-client.graph.txt
mise run macos -- --run
```

The build refuses a value that isn't a GUID, and reads the bundle back as it does for Gmail.

**3. Sign in, and see what your organisation allows.** A personal Outlook.com account shows the
consent screen and works. For a **work or school** mailbox, the organisation decides whether you
can consent to an app yourself, and you find out at the sign-in:

| What you see | What it means | What you can do |
|---|---|---|
| A consent screen listing the permissions above | Your organisation lets users consent | Accept, and the account is added |
| **Need admin approval**, with a form to request it | User consent is restricted, but the organisation reviews requests | Submit the request with a short reason. An administrator approves it or doesn't |
| **Need admin approval**, with no form, or an error naming a blocked app | Users can't consent and there's no request route | Ask your IT department. Until they approve the app, Sift can't read this mailbox |

Expect one of the last two for most schools and companies. Microsoft's recommended setting lets
users consent only to apps from a *verified publisher*, and only to low-risk permissions.
Mail.ReadWrite isn't one of those, and a personal registration has no verified publisher. Sift
can't get around this, and won't borrow another application's client ID to try: the organisation's
approval is the only route.

**Removing a Microsoft account.** Microsoft gives a public client no way to revoke its own grant,
so removing the account erases it locally only. To remove the grant too, revoke Sift from your
Microsoft account's *Apps and services* page, or for a work or school account, from *My Apps*.
