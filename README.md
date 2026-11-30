# Project Zomboid Launcher

Launcher comunitário para Windows 10/11 x64. A interface usa React e Tauri; download, extração e abertura do jogo são feitos pelo backend Rust.

## Para quem vai jogar

1. Abra o instalador Project Zomboid Launcher.
2. Mantenha a pasta sugerida ou escolha outra.
3. Clique em Baixar e instalar e aguarde o download e a extração.
4. Clique em Jogar agora.

O download tem aproximadamente 5,24 GB e a pasta instalada fica perto de 10 GB. Reserve cerca de 16 GB livres durante a instalação. O launcher instala o próprio aplicativo no perfil do usuário e não precisa de privilégios de administrador.

O arquivo baixado fica ao lado da pasta escolhida enquanto instala e é removido quando a instalação termina. Em caso de interrupção, o próximo download tenta continuar o arquivo parcial.

## Para desenvolvimento

Requisitos: Node.js, Rust com toolchain MSVC e Microsoft C++ Build Tools.

Comandos: npm install, npm run tauri dev e npm run tauri build.

O instalador NSIS é gerado em src-tauri/target/release/bundle/nsis. Ele é instalado para o usuário atual. O Tauri usa o WebView2 do Windows e verifica esse componente durante a instalação do launcher.

O launcher não está assinado digitalmente. O SmartScreen pode exibir um aviso na primeira execução; confira se o instalador veio da fonte esperada.

## Publicar uma atualização

Atualize a versão em `src-tauri/tauri.conf.json`, envie uma tag `v<versão>` correspondente e o GitHub Actions compilará o instalador assinado, publicará a release e atualizará `latest.json`. A chave privada de assinatura fica no segredo `TAURI_SIGNING_PRIVATE_KEY` do repositório; a chave pública já está configurada no app.
