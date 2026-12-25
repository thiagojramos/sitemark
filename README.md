# SiteMark

Português (Brasil) | [English (US)](README.en-US.md)

App para Windows que baixa o favicon de um site e salva em `.ico` com quadros de 16 a 256 px.

O executável é portátil (`SiteMark.exe`) e usa o WebView2, que já vem no Windows 11. As configurações e o histórico ficam em `%APPDATA%\SiteMark`.

## O que faz

- Busca por link ou pelo nome do site. Na busca por nome, mostra uma prévia dos sites encontrados antes do download.
- As fontes (HTML, manifest, caminhos da raiz e serviços de fallback) são consultadas em paralelo, e os ícones aparecem enquanto chegam.
- Pré-visualização em fundo claro e escuro, tamanhos reais de 16 a 64 px e ajustes antes de salvar (recortar margem, fundo, cantos, margem interna).
- Lote: vários links ou nomes, um por linha.
- Conversão de arquivos locais (`.svg`, `.png`, `.webp`, `.ico`, `.jpg`, `.gif`) e processamento de uma pasta inteira.
- Histórico dos ícones salvos.
- Se o `.ico` já existir, a política padrão guarda o antigo em `Originais/` e substitui. As outras opções (perguntar, ou salvar com sufixo `_2`) ficam nas Configurações.

## Requisitos para compilar

- Rust (toolchain MSVC)
- Node.js
- CMake, NASM e LLVM (necessários para compilar o cliente HTTP que imita o Chrome)

No Windows:

```bat
winget install Kitware.CMake NASM.NASM LLVM.LLVM
```

## Compilar

```bat
npm install
build.bat
```

O `build.bat` roda os testes do motor, gera a interface e compila `SiteMark.exe`.

Para só testar o motor:

```bat
cargo test -p engine
cargo test -p engine --test smoke_network -- --ignored --nocapture
```

## Estrutura

- `engine/` — motor em Rust: rede, descoberta de ícones, imagem, busca por nome, salvamento e conversão de pasta
- `src-tauri/` — app Tauri e comandos
- `ui/` — interface em Svelte
