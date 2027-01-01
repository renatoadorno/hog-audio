//! O que as regras do domínio prometem para qualquer entrada, e não só para os exemplos dos testes de cada módulo.
//!
//! Onde a promessa é sobre as amostras, quem confere faz a conta com elas, sem perguntar à regra. Uma falha
//! imprime a menor entrada que a reproduz.

#![cfg(test)]

mod format;
mod queue;
mod transitions;
mod verdict;
mod volume;
