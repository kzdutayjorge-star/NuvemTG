//! Interface language: English by default, Portuguese as an option.
use std::sync::atomic::{AtomicBool, Ordering};

static PT: AtomicBool = AtomicBool::new(false);

pub fn pt() -> bool {
    PT.load(Ordering::Relaxed)
}

pub fn set_pt(on: bool) {
    PT.store(on, Ordering::Relaxed);
}

/// Translates a fixed interface text. Unknown texts are returned unchanged.
pub fn t(s: &str) -> &str {
    if pt() {
        lookup(s).unwrap_or(s)
    } else {
        s
    }
}

pub fn lookup(s: &str) -> Option<&'static str> {
    TABLE.iter().find(|(en, _)| *en == s).map(|(_, pt)| *pt)
}

const TABLE: &[(&str, &str)] = &[
    ("Videos", "Vídeos"),
    ("Images", "Imagens"),
    ("Audio", "Áudio"),
    ("Documents", "Documentos"),
    ("Archives", "Compactados"),
    ("Other", "Outros"),
    ("Newest first", "Mais recentes"),
    ("Largest first", "Maiores primeiro"),
    ("Name (A-Z)", "Nome (A-Z)"),
    ("All types", "Todos os tipos"),
    ("Invalid API ID or API HASH.", "API ID ou API HASH inválidos."),
    (
        "First-time setup. Get your API ID and API HASH at my.telegram.org, under API development tools.",
        "Primeira configuração. Pegue seu API ID e API HASH em my.telegram.org, na opção API development tools.",
    ),
    ("Continue", "Continuar"),
    ("Check both fields. The API ID has digits only.", "Confira os dois campos. O API ID tem só números."),
    (
        "Sign in with your Telegram account to keep your files in the cloud.",
        "Entre com sua conta do Telegram para guardar seus arquivos na nuvem.",
    ),
    ("Phone with country code, e.g. +1 555 123 4567", "Telefone com DDI, ex: +55 11 91234 5678"),
    ("Send code", "Receber código"),
    ("We sent a code to your Telegram. Type it here.", "Enviamos um código para o seu Telegram. Digite ele aqui."),
    ("5-digit code", "Código de 5 dígitos"),
    ("Sign in", "Entrar"),
    (
        "Your account has two-step verification. Type your Telegram password.",
        "Sua conta tem verificação em duas etapas. Digite sua senha do Telegram.",
    ),
    ("Password", "Senha"),
    ("Please wait...", "Aguarde..."),
    ("Use another number", "Usar outro número"),
    ("Your login is saved only on this computer.", "Seu login fica salvo apenas neste computador."),
    ("Dashboard", "Painel"),
    ("My files", "Meus arquivos"),
    ("Sign out", "Sair da conta"),
    ("User", "Usuário"),
    ("Signed in as", "Conectado como"),
    ("See how much space you have freed up.", "Veja quanto espaço você já ganhou."),
    ("Everything stored in your Telegram account.", "Tudo que está guardado na sua conta do Telegram."),
    ("+  Upload files", "+  Enviar arquivos"),
    ("+  Folder", "+  Pasta"),
    ("Refresh", "Atualizar"),
    ("Delete from PC after upload", "Apagar do PC depois de enviar"),
    ("Preparing...", "Preparando..."),
    ("Cancel", "Cancelar"),
    ("Delete", "Excluir"),
    ("Download", "Baixar"),
    ("Loading your files...", "Carregando seus arquivos..."),
    (
        "No files yet. Click Upload files or drop files here to get started.",
        "Nenhum arquivo ainda. Clique em Enviar arquivos ou solte arquivos aqui para começar.",
    ),
    ("Files in the cloud", "Arquivos na nuvem"),
    ("Stored on Telegram", "Guardado no Telegram"),
    ("Freed on this PC", "Liberado neste PC"),
    ("Free on this PC", "Livre neste PC"),
    ("This computer's disk", "Disco deste computador"),
    ("Could not read the disk.", "Não foi possível ler o disco."),
    ("File types", "Tipos de arquivo"),
    ("No files yet.", "Sem arquivos ainda."),
    ("Recently uploaded", "Enviados recentemente"),
    ("View all", "Ver todos"),
    ("Search files by name", "Buscar arquivo pelo nome"),
    ("Nothing found.", "Nada encontrado."),
    ("Choose the files to upload", "Escolha os arquivos para enviar"),
    ("Choose the folder to upload", "Escolha a pasta para enviar"),
    ("Save as", "Salvar como"),
    ("Drop to upload", "Solte para enviar"),
    ("Wait for the current transfer to finish first.", "Espere a transferência atual terminar primeiro."),
    ("No files found there.", "Nenhum arquivo encontrado ali."),
    (
        "The files will be DELETED from this computer after the upload.\n\nThey will exist only on Telegram. If your account is lost or banned, they cannot be recovered.\n\nContinue?",
        "Os arquivos serão APAGADOS deste computador depois do envio.\n\nEles ficarão apenas no Telegram. Se sua conta for perdida ou banida, não tem como recuperar.\n\nContinuar?",
    ),
    (
        "Wait for the transfer to finish, or cancel it, before signing out.",
        "Espere a transferência terminar ou cancele antes de sair.",
    ),
    ("Sign out on this computer?\nYour files stay in the cloud.", "Sair da conta neste computador?\nSeus arquivos continuam na nuvem."),
    ("Connecting to Telegram...", "Conectando ao Telegram..."),
    // messages from the Telegram side
    ("Telegram asked you to wait a little before trying again.", "O Telegram pediu para esperar um pouco antes de tentar de novo."),
    ("Invalid number. Include the country code, e.g. +1 555 123 4567.", "Número inválido. Use o formato +55 11 91234 5678."),
    ("This number is banned from Telegram.", "Este número está banido do Telegram."),
    ("Wrong code.", "Código incorreto."),
    ("The code expired. Request a new one.", "O código expirou. Peça um novo."),
    ("Wrong password.", "Senha incorreta."),
    ("API ID or API HASH is invalid.", "API ID ou API HASH inválidos."),
    ("Your login expired. Sign in again.", "Seu login expirou. Entre de novo."),
    ("Telegram rejected the file. Try again.", "O Telegram recusou o arquivo. Tente de novo."),
    ("No connection to Telegram. Check your internet.", "Sem conexão com o Telegram. Confira sua internet."),
    ("App not configured.", "App não configurado."),
    ("Request the code first.", "Peça o código primeiro."),
    (
        "This number has no Telegram account yet. Create one in the Telegram app first.",
        "Este número ainda não tem conta no Telegram. Crie a conta no app do Telegram primeiro.",
    ),
    ("Request the code again.", "Peça o código de novo."),
    ("Click Use another number and try again.", "Clique em Usar outro número e tente de novo."),
    ("Telegram did not confirm the file size. Try again.", "O Telegram não confirmou o tamanho do arquivo. Tente de novo."),
    ("This file is incomplete in the cloud (parts are missing).", "Este arquivo está incompleto na nuvem (faltam pedaços)."),
    ("One of the parts no longer exists on Telegram.", "Um dos pedaços não existe mais no Telegram."),
    (
        "The download size does not match the original. Try again.",
        "O download veio com tamanho diferente do original. Tente de novo.",
    ),
    (
        "The downloaded file does not match the original (integrity check failed). Try again.",
        "O arquivo baixado não bate com o original (falha na verificação). Tente de novo.",
    ),
];
