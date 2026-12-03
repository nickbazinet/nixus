/**
 * Terms of Service and Privacy Policy, English. Section order is the disclosure
 * order AD-13 requires; keep the two documents in step with each other, and
 * with their French counterparts in `legal.fr.ts`.
 */

import type { LegalDocument } from "./types";

export const TERMS_EN: LegalDocument = {
  heading: "Terms of Service",
  intro:
    "These terms govern your use of the Nixus desktop app and of the optional Nixus Cloud services. Nixus is beta software provided as-is.",
  sections: [
    {
      heading: "Acceptance",
      paragraphs: [
        "By installing or using Nixus you agree to these terms and to the Privacy Policy. If you do not agree, do not use the app.",
      ],
    },
    {
      heading: "AI features",
      paragraphs: [
        "Nixus includes optional AI features. They only run when you invoke them, and running one transmits that request's content — which may include financial transactions and an uploaded statement image or PDF — off your device for processing.",
        "By default you supply your own AI provider credentials (AWS Bedrock or OpenAI). Those requests go directly from your device to that provider under your own agreement with them, and Nixus infrastructure is not involved.",
        "If your account has Nixus Cloud premium enabled, AI requests are instead transmitted through Nixus's own infrastructure to Amazon Bedrock, operated by Amazon Web Services. Nixus selects the model and applies a monthly limit on the number of requests. Processing uses a cross-region Bedrock inference profile scoped to the United States, so a request may be processed in any US AWS region, which may be outside your country of residence. See the Privacy Policy for how this content is handled.",
        "On a premium account, hosted AI takes precedence: an eligible request is sent through Nixus to Amazon Bedrock even when you have configured your own AI provider for that feature. Nixus does not offer an in-app setting to choose between them. Your own provider is used only when hosted AI is unavailable, when your monthly quota is exhausted, or when your account is not premium.",
      ],
    },
    {
      heading: "Request quota",
      paragraphs: [
        "Premium hosted AI is subject to a monthly request quota and to an overall service capacity limit, both set at Nixus's discretion and adjustable without notice. When your quota is exhausted, when the service is unavailable, or when hosted AI is disabled, Nixus falls back to any AI provider you have configured yourself where that provider supports the feature. Where no fallback is possible, the feature reports an error. No other part of the app is affected.",
      ],
    },
    {
      heading: "Optional Nixus Cloud storage",
      paragraphs: [
        "Some Nixus Cloud features can keep a copy of your data in Nixus-operated cloud storage. They are available to eligible Nixus Cloud accounts and never apply to a local profile. The Privacy Policy explains how that copy is stored and who could technically read it.",
        "Sync is off for a local profile, which is the default way to use Nixus and needs no account. When you sign in with a Nixus Cloud account on a plan that includes sync, sync is turned on automatically for that Cloud profile and its records are copied to Nixus Cloud. You can turn it off for that profile at any time, and you can keep using a local profile instead.",
        "These features are part of the beta. Their availability is not guaranteed: they may be changed, interrupted, or withdrawn, and transfers may fail or be delayed. Nixus may suspend them for an account, including for abuse or excessive cost. If an account stops being eligible, they stop working, and the app keeps working with your local data.",
      ],
    },
    {
      heading: "Nixus households",
      paragraphs: [
        "A household lets you and one other person share a ledger. Both of you need a Nixus Cloud plan that includes the household capability, and a household holds two people and no more. Either member can invite the other and rename the household, and either can leave or remove the other member; both of those ask for confirmation and take effect immediately.",
        "A household has its own shared ledger, separate from each member's own one. What you choose to share from your personal records — an account, an asset or a debt — is published to the household as a single line: its name, its type, its institution and its balance. Your own transactions, your budget and the rest of your personal ledger are never part of it and are never readable by the other member.",
        "When a member leaves or is removed, they keep a full private copy of the shared ledger on their own computer, as a new local profile that no longer syncs. Their shared items disappear from the household, and the copies they had published to Nixus Cloud — together with anything still waiting to be delivered to them — are deleted. The remaining member keeps the live household.",
        "If a member's plan stops including the household capability, that member's household access becomes read-only for 7 days and the other member is unaffected. If the capability does not come back within those 7 days, Nixus removes them from the household, keeping the copy described above. Removal is enforced by Nixus's servers and does not depend on the app ever being opened again.",
        "A household left with one member stays active, and that member can invite someone again. When the last member leaves, the household is archived: its cloud copy is retained and is never deleted by a billing event. To have an archived household erased, email the address in the Privacy Policy; this is handled manually today.",
      ],
    },
    {
      heading: "Your Nixus Cloud profile",
      paragraphs: [
        "Every Nixus Cloud account has one profile — first and last name, date of birth, income bracket and its currency, country and state, province, or region, and an optional picture — stored in a Nixus-operated database on Amazon Web Services in the United States. You can edit it from the desktop app or from account.nixusapp.com; both require an internet connection to save. A local profile with no Nixus Cloud account keeps this information on your device only.",
        "account.nixusapp.com uses one essential, first-party cookie to keep you signed in there. Signing in or out on the account website is independent of your desktop app session. \"Delete everything\" in the desktop app removes the on-device copy of your profile but does not delete the Nixus Cloud profile itself; to have that deleted, email the address in the Privacy Policy, which is handled manually today.",
      ],
    },
    {
      heading: "Accounts and premium access",
      paragraphs: [
        "A Nixus Cloud account is required for hosted AI. Premium hosted-AI capability comes with a paid Nixus Cloud plan that includes it, or is granted by Nixus directly. Nixus may suspend or revoke hosted-AI access, including for abuse or excessive cost.",
      ],
    },
    {
      heading: "Nixus Cloud billing",
      paragraphs: [
        "Nixus Cloud subscriptions are sold through Stripe. Stripe is the seller of record: you purchase, manage, and cancel your subscription on Stripe-hosted pages opened outside the app, and Stripe is the party you are buying from, not Nixus.",
        "Refunds and disputes go through Stripe. Stripe can issue a refund within 60 days of a charge without needing Nixus's approval, and Nixus takes no action of its own on a dispute beyond recording the resulting subscription state.",
        "Prices are listed in Canadian dollars. If you are outside Canada, you may be charged in your own currency at checkout, at the rate that applies on the day, and tax is included in what you pay. Stripe calculates, collects, and remits that tax, including GST/HST in Canada and VAT across the European Union; Nixus does not handle it directly.",
        "Upgrading to a higher plan takes effect immediately. Downgrading or cancelling takes effect at the end of your current billing period, and if a payment fails, Stripe retries it on its own schedule while your subscription stays live. Losing a paid plan never deletes your data; it only turns off the capability tied to that plan.",
      ],
    },
    {
      heading: "Free trial",
      paragraphs: [
        "NixusCloud Advance billed monthly may be offered with a 7-day free trial. A payment card is required to start it, and nothing is charged during the trial.",
        "At the end of the 7 days the trial converts automatically into a paid NixusCloud Advance monthly subscription at the then-current price, and your card is charged then and on each monthly renewal until you cancel. The trial does not apply to the yearly price or to NixusCloud Classic.",
        "You can cancel at any time before the trial ends, from account.nixusapp.com, and you will not be charged. Cancelling during the trial keeps your Advance capabilities until the day the trial was due to end and then returns the account to the free plan. Records stored on your own computer are not affected.",
        "The trial is intended as one per person. Nixus may decline or withdraw a trial, including for a repeat trial or where it is being used abusively, and may change or end the offer for new subscriptions at any time. A trial already running is not affected by a change to the offer.",
      ],
    },
    {
      heading: "Not professional advice",
      paragraphs: [
        "Nixus is a tracking tool. Nothing it produces — including AI-generated categorizations, advice, or insights — is tax, legal, accounting, or investment advice. AI output can be wrong. You are responsible for reviewing it before relying on it.",
      ],
    },
    {
      heading: "Your data and backups",
      paragraphs: [
        "Your records are stored in a local database on your device. Nixus holds no copy of them unless you turn on an optional Nixus Cloud feature, which stores a copy as described above and in the Privacy Policy. Nixus does not operate a backup service, and keeping your own backups is your responsibility.",
      ],
    },
    {
      heading: "Warranty and liability",
      paragraphs: [
        "Nixus is in beta and is provided \"as is\", without warranty of any kind. To the maximum extent permitted by law, Nixus and its author are not liable for any loss or damage arising from your use of the app, including data loss or decisions made from AI output.",
      ],
    },
    {
      heading: "Changes",
      paragraphs: [
        "These terms may change as the product develops. Material changes affecting how your data is handled will be reflected here and in the Privacy Policy before the corresponding feature ships.",
      ],
    },
  ],
  contactHeading: "Contact",
  contactBody: "Questions about these terms:",
};

export const PRIVACY_POLICY_EN: LegalDocument = {
  heading: "Privacy Policy",
  intro:
    "Nixus is local-first: by default your financial records are stored on your own device and Nixus holds no copy of them. This policy explains the two things that change that, and neither happens unless you choose it: the optional AI features, and optional Nixus Cloud storage.",
  sections: [
    {
      heading: "What stays on your device",
      paragraphs: [
        "Budgets, transactions, accounts, income, assets, net worth history, vehicles, and maintenance records are stored only in a local database on your machine. There is no account required to use them and no bank connection. By default nothing is uploaded; the two exceptions are the AI features you invoke and Nixus Cloud storage, which applies only to a profile you have signed in to a Nixus Cloud account. AI provider credentials you enter are stored in your operating system's credential store, never transmitted to Nixus.",
      ],
    },
    {
      heading: "Optional Nixus Cloud storage",
      paragraphs: [
        "Some Nixus Cloud features can keep a copy of your data in Nixus-operated cloud storage. They require a Nixus Cloud account, and they never apply to a local profile: if you use Nixus without an account, nothing is uploaded.",
        "Sync is off for a local profile, which is the default way to use Nixus and needs no account. When you sign in with a Nixus Cloud account on a plan that includes sync, sync is turned on automatically for that Cloud profile and its records are copied to Nixus Cloud. You can turn it off for that profile at any time, and you can keep using a local profile instead if you would rather nothing was uploaded.",
        "That copy is stored on Amazon Web Services in the United States and is encrypted in transit and at rest. It is not end-to-end encrypted: Nixus does not read your records, but a Nixus administrator with access to that AWS account could technically do so, and so could AWS.",
        "Turning a cloud feature off stops transfers but does not delete the copy. To have it deleted, email the address at the bottom of this page; requests are handled manually.",
      ],
    },
    {
      heading: "Nixus households",
      paragraphs: [
        "A household is shared between two people and needs, on both sides, a Nixus Cloud plan that includes it. Two separate things are stored for it, and it is worth knowing which is which.",
        "The membership record itself is held in a Nixus-operated database on Amazon Web Services in the United States, and it holds membership metadata only: each member's Nixus Cloud account identifier, the display name they chose, the household's name, timestamps, and an audit trail of membership events. An invitee's email address is never stored — an invitation keeps it only as a keyed hash, which cannot be turned back into an address.",
        "The household ledger itself — the budget, transactions, accounts and net worth history you keep together — is stored exactly the way personal Nixus Cloud sync is stored: in Nixus-operated cloud storage on Amazon Web Services in the United States, encrypted in transit and at rest, and not end-to-end encrypted. It is readable by that household's members and, as with personal sync, a Nixus administrator with access to that AWS account could technically read it, and so could AWS.",
        "Who can read what: the two members read the shared ledger. Neither member can read the other's personal ledger — it is not on their computer, and Nixus's servers do not hand it over. An item you share from your personal records is published to the household as one line, carrying only its name, its type, its institution and its balance; the transactions behind it stay personal.",
        "When a member leaves or is removed, the items they had published to the household, and anything still waiting to be delivered to them, are deleted from Nixus Cloud. They keep a private copy of the shared ledger on their own computer, and the household's own copy stays with the remaining member. When the last member leaves, the household is archived rather than deleted: the cloud copy is retained, and no billing event deletes it.",
        "To have an archived household, or a household's stored data, erased, email the address at the bottom of this page; requests are handled manually. Nixus does not record an email address, a display name, a household name or any financial value in its logs.",
      ],
    },
    {
      heading: "Your Nixus Cloud profile",
      paragraphs: [
        "Every Nixus Cloud account, including free accounts, has a profile: first and last name, date of birth, income bracket and its currency, country and state, province, or region, and an optional profile picture. It is stored in a Nixus-operated database on Amazon Web Services in the United States, keyed to your account, and is never sold or shared, and never used for advertising.",
        "You edit it from the Nixus desktop app or from account.nixusapp.com; saving a change needs an internet connection either way. The desktop app keeps a read-only copy on your computer so it can show the profile and work offline between edits. Transfers between your device, the account website, and Nixus's servers use TLS.",
        "If you use Nixus without a Nixus Cloud account, your profile stays on that device only and is never uploaded. If you already had a profile on a computer before this feature existed, Nixus asks before uploading it the first time; declining keeps it on that computer and you are not asked again.",
        "\"Delete everything\" in the app removes the copy on that computer, but it does not delete your Nixus Cloud profile, which reappears the next time you sign in anywhere. To have the Nixus Cloud profile itself deleted, email the address at the bottom of this page; this is handled manually today.",
        "account.nixusapp.com uses one essential cookie to keep you signed in on that site. It is first-party, cannot be read by page scripts, and is only sent over an encrypted connection. Signing out of the website does not sign you out of the desktop app, and signing out of the desktop app does not sign you out of the website. This cookie is not an analytics or advertising cookie, and none are added by this feature.",
        "Nixus does not record your profile values, your picture, or any token or cookie in its logs. What it logs for operating the service is your account identifier, the route called, the response status, timing, and sizes.",
      ],
    },
    {
      heading: "Nixus Cloud payments",
      paragraphs: [
        "Nixus stores no card data of any kind: no card number, no card fragment, no CVV, no raw payment method. There is no path by which card data reaches a Nixus system. Nixus renders no card field on any surface; checkout and subscription management happen on Stripe-hosted pages opened out of process, and Stripe is Nixus's payment processor.",
        "What Nixus does store for billing is your account identifier, your plan, your subscription status, your current billing period's end date, and the customer and subscription identifiers Stripe assigns you. That is used to grant the capabilities your plan includes and to support you if something goes wrong.",
        "Stripe holds everything else about your payment: your card details, your billing address, and your payment history. Stripe's own privacy terms, not this one, govern what it holds and for how long.",
        "Nixus never sells or shares your billing data and never uses it for advertising.",
      ],
    },
    {
      heading: "What leaves your device, and when",
      paragraphs: [
        "Only when you invoke an AI feature. There is no background transmission. At that point the content of that single request leaves your device. Depending on your configuration that content goes to one of two places.",
      ],
    },
    {
      heading: "Your own AI provider",
      paragraphs: [
        "By default, the request goes directly from your device to the provider you configured — AWS Bedrock or OpenAI — using your own credentials. Nixus infrastructure is not in that path and cannot see the request. That provider's own privacy terms apply.",
      ],
    },
    {
      heading: "Nixus Cloud premium hosted AI",
      paragraphs: [
        "If premium hosted AI is enabled on your account, your financial prompts and any uploaded statement image or PDF are transmitted through Nixus's own infrastructure to Amazon Bedrock, operated by Amazon Web Services, for processing.",
        "Note which path a request takes. On a premium account, an eligible request goes through Nixus to Amazon Bedrock even if you have entered your own AWS or OpenAI credentials, and there is no in-app switch to prefer your own provider. Your own credentials are used only when hosted AI is unavailable, out of quota, or not enabled on your account. If you want every request to go directly to your own provider instead, ask us to disable premium hosted AI on your account.",
        "Nixus does not store the prompt, the attached statement, the model's response, or the file name in its own databases or logs. Request content exists in Nixus's systems only in memory, for the duration of that one request.",
      ],
    },
    {
      heading: "Two limits on that guarantee",
      paragraphs: [
        "The non-retention guarantee above covers Nixus-controlled systems only. It does not bind Amazon Web Services. AWS may process and, under Bedrock's terms and its abuse-detection policies, retain request content. Nixus does not control or override that.",
        "Hosted AI uses a cross-region Amazon Bedrock inference profile scoped to the United States, so an individual request may be processed in any US AWS region and is not confined to a single one. That processing may be outside your country of residence, and AWS's terms for the handling region apply to it.",
      ],
    },
    {
      heading: "Request quota and fallback",
      paragraphs: [
        "Hosted AI is subject to a monthly request quota. When it is exhausted, unavailable, or disabled, Nixus falls back to any AI provider you configured yourself where that provider supports the feature, and otherwise reports an error. Your records and the rest of the app are unaffected.",
      ],
    },
    {
      heading: "No sale of personal information",
      paragraphs: [
        "Nixus does not sell your personal information and does not use your financial content to train models.",
      ],
    },
    {
      heading: "Website analytics",
      paragraphs: [
        "This marketing website uses privacy-preserving aggregate analytics and does not have access to any data from the desktop app.",
      ],
    },
  ],
  contactHeading: "Contact",
  contactBody: "Questions about this policy, or a request concerning your data:",
};
