#!/bin/sh
# Installe maxxer pour l'utilisateur courant, sans droits administrateur :
#   curl -fsSL https://usemaxxer.com/install.sh | sh
#
# Télécharge le binaire de cette machine depuis la dernière release, vérifie sa
# somme dans SHA256SUMS et, si minisign est installé, sa signature. Installe
# dans ~/.local/bin (ou MAXXER_INSTALL_DIR) et ajoute ce dossier au PATH dans la
# configuration du shell, sauf si MAXXER_NO_MODIFY_PATH est définie.
#
# Pour les tests seulement : MAXXER_INSTALL_URL (dossier de téléchargement) et
# MAXXER_INSTALL_PUBKEY (clé publique minisign) remplacent ceux de la release.

set -eu

BASE=${MAXXER_INSTALL_URL:-https://github.com/Antttoine67/maxxer-releases/releases/latest/download}
DOSSIER=${MAXXER_INSTALL_DIR:-$HOME/.local/bin}
# Clés publiques de cli/crates/maxxer/maxxer.pub et maxxer-secours.pub.
CLES="RWRr3qicV4uQ0dG84LIBsDK83XOaVZr0xPKV2XxB10ppMVhBTql5XKrP RWQOuxTNru16TUAtR6/y8tvphmRnnzN7GagwADdqqhebeMBsjTjE87V3"
if [ -n "${MAXXER_INSTALL_PUBKEY:-}" ]; then
    CLES=$MAXXER_INSTALL_PUBKEY
fi

echec() {
    echo "maxxer: $*" >&2
    exit 1
}

sources() {
    echec "$1 Get help: https://github.com/Antttoine67/maxxer-releases/issues"
}

# Ajoute $DOSSIER au PATH des prochains terminaux et met dans $config le fichier
# modifié. Échoue sans rien écrire si ce n'est pas possible.
ajouter_au_path() {
    [ -z "${MAXXER_NO_MODIFY_PATH:-}" ] || return 1
    # Un chemin relatif ou avec un caractère spécial n'est pas écrit.
    case "$DOSSIER" in
        *[!A-Za-z0-9/._\ @+-]*) return 1 ;;
        /*) ;;
        *) return 1 ;;
    esac
    ligne="export PATH=\"$DOSSIER:\$PATH\""
    case "${SHELL:-}" in
        */zsh) config=${ZDOTDIR:-$HOME}/.zshrc ;;
        */bash)
            config=$HOME/.bashrc
            # Terminal ouvre un shell de connexion sur macOS : bash n'y lit que
            # le premier de ces fichiers.
            if [ "$systeme" = Darwin ]; then
                config=$HOME/.bash_profile
                for f in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
                    if [ -f "$f" ]; then
                        config=$f
                        break
                    fi
                done
            fi
            ;;
        */fish)
            config=${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/maxxer.fish
            ligne="set -gx PATH \"$DOSSIER\" \$PATH"
            ;;
        *) config=$HOME/.profile ;;
    esac
    # Déjà écrite par une installation précédente.
    if [ -f "$config" ] && grep -qxF "$ligne" "$config"; then
        return 0
    fi
    mkdir -p "$(dirname "$config")" 2>/dev/null || return 1
    { printf '\n# maxxer\n%s\n' "$ligne" >>"$config"; } 2>/dev/null
}

# Tout est dans une fonction appelée à la fin : un script coupé pendant
# `curl | sh` ne fait rien.
installer() {
    # Cible publiée de cette machine.
    systeme=$(uname -s)
    processeur=$(uname -m)
    case "$systeme/$processeur" in
        Linux/x86_64 | Linux/amd64)
            if ldd --version 2>&1 | grep -qi musl; then
                sources "No download available for Linux musl."
            fi
            cible=x86_64-unknown-linux-gnu
            ;;
        Darwin/arm64 | Darwin/aarch64) cible=aarch64-apple-darwin ;;
        Darwin/x86_64) cible=x86_64-apple-darwin ;;
        *) sources "No download available for $systeme $processeur." ;;
    esac
    nom="maxxer-$cible"

    # https seulement, sauf vers cette machine (tests).
    case "$BASE" in
        https://*) protocole='=https' ;;
        http://127.0.0.1:* | http://localhost:*)
            # Exactement `http://hôte:<port>` puis rien ou `/` : pas de `@`
            # qui cacherait un autre hôte.
            port=${BASE#http://*:}
            port=${port%%/*}
            case "$BASE" in
                *@*) echec "MAXXER_INSTALL_URL must start with https://" ;;
            esac
            case "$port" in
                '' | *[!0-9]*) echec "MAXXER_INSTALL_URL must start with https://" ;;
            esac
            protocole='=http'
            ;;
        *) echec "MAXXER_INSTALL_URL must start with https://" ;;
    esac

    # curl seulement : il refuse une redirection vers http (--proto-redir).
    command -v curl >/dev/null 2>&1 ||
        echec "Install curl (for example, sudo apt install curl), then run this command again."
    telecharger() {
        curl -fsSL --proto "$protocole" --proto-redir "$protocole" -o "$2" "$BASE/$1"
    }

    if command -v sha256sum >/dev/null 2>&1; then
        somme() { sha256sum "$1" | cut -d ' ' -f 1; }
    elif command -v shasum >/dev/null 2>&1; then
        somme() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
    else
        echec "Install sha256sum or shasum to verify maxxer."
    fi

    temp=$(mktemp -d)
    trap 'rm -rf "$temp"' EXIT
    trap 'exit 1' HUP INT TERM

    echo "Downloading $nom..."
    telecharger "$nom" "$temp/$nom" || echec "Could not download $nom."
    telecharger SHA256SUMS "$temp/SHA256SUMS" || echec "Could not download SHA256SUMS."

    attendue=$(awk -v n="$nom" '$2 == n || $2 == "*" n { print $1 }' "$temp/SHA256SUMS")
    [ -n "$attendue" ] || echec "$nom is missing from SHA256SUMS. Nothing was installed."
    [ "$(somme "$temp/$nom")" = "$attendue" ] ||
        echec "SHA-256 checksum mismatch for $nom. Nothing was installed."

    if command -v minisign >/dev/null 2>&1; then
        telecharger "$nom.minisig" "$temp/$nom.minisig" ||
            echec "Could not find $nom.minisig. Nothing was installed."
        signee=
        for cle in $CLES; do
            if commentaire=$(minisign -V -Q -P "$cle" -m "$temp/$nom" -x "$temp/$nom.minisig" 2>/dev/null); then
                signee=$commentaire
                break
            fi
        done
        case "$signee" in
            "maxxer "*" $cible") echo "Signature verified: $signee." ;;
            *) echec "Invalid signature for $nom. Nothing was installed." ;;
        esac
    else
        echo "minisign is missing. Only the SHA-256 checksum was verified."
    fi

    chmod 755 "$temp/$nom"
    # Essayé avant l'installation : un maxxer déjà installé reste intact.
    version=$("$temp/$nom" --version 2>/dev/null) || version=
    case "$version" in
        "maxxer "*) ;;
        *) echec "$nom won't start on this system. Nothing was installed. Get help: https://github.com/Antttoine67/maxxer-releases/issues" ;;
    esac

    mkdir -p "$DOSSIER" || echec "Could not create $DOSSIER."
    # Copie dans un fichier neuf à côté puis renommage : jamais de binaire à
    # moitié écrit, jamais un fichier ou lien préparé par un autre.
    neuf=$(mktemp "$DOSSIER/.maxxer.XXXXXX") || echec "Could not write to $DOSSIER."
    if ! { cp "$temp/$nom" "$neuf" && chmod 755 "$neuf" && mv -f "$neuf" "$DOSSIER/maxxer"; }; then
        rm -f "$neuf"
        echec "Could not install maxxer in $DOSSIER."
    fi

    echo "$version installed at $DOSSIER/maxxer."
    case ":$PATH:" in
        *":$DOSSIER:"*) ;;
        *)
            echo
            if ajouter_au_path; then
                echo "Added $DOSSIER to your PATH in $config."
                echo "Open a new terminal to use maxxer, or run this command in this one:"
            else
                echo "$DOSSIER is missing from your PATH. Add this line to your shell configuration, then open a new terminal:"
            fi
            case "${SHELL:-}" in
                */fish) echo "  set -gx PATH \"$DOSSIER\" \$PATH" ;;
                *) echo "  export PATH=\"$DOSSIER:\$PATH\"" ;;
            esac
            echo
            ;;
    esac
    echo
    echo "Next step, run:"
    echo "  maxxer login"
    echo "It links this computer, then offers to send your usage."
    echo "To see what would be sent first, run maxxer inspect."
    echo "maxxer keeps itself up to date after each sync. To turn that off, run maxxer update off."
    echo "Docs: https://usemaxxer.com/docs"
}

installer
