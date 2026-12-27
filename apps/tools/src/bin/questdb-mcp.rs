//! Stdio MCP bridge to the configured QuestDB SQL endpoint.
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    time::Duration,
};

type Error = Box<dyn std::error::Error>;
const LIMIT: u64 = 5000;

fn tools() -> Value {
    json!({"tools":[
        {"name":"list_tables", "description":"List QuestDB tables and their partitioning.",
         "inputSchema":{"type":"object","properties":{}}},
        {"name":"describe_table", "description":"Read the columns of a QuestDB table.",
         "inputSchema":{"type":"object","properties":{"table":{"type":"string"}},"required":["table"]}},
        {"name":"query", "description":"Run one QuestDB SQL statement. Writes and schema changes are permanent.",
         "inputSchema":{"type":"object","properties":{
             "sql":{"type":"string"},"max_rows":{"type":"integer","minimum":1,"maximum":LIMIT}},
             "required":["sql"]}}
    ]})
}

async fn sql(client: &Client, endpoint: &str, query: &str, rows: u64) -> Result<Value, Error> {
    let limit = format!("0,{rows}");
    let response = client
        .get(endpoint)
        .query(&[("query", query), ("limit", &limit)])
        .send()
        .await?;
    let status = response.status();
    let body: Value = response.json().await?;
    if let Some(error) = body.get("error").and_then(Value::as_str) {
        return Err(error.to_owned().into());
    }
    if !status.is_success() {
        return Err(format!("QuestDB returned HTTP {status}").into());
    }
    if let Some(columns) = body.get("columns").and_then(Value::as_array) {
        let names: Vec<_> = columns
            .iter()
            .filter_map(|column| column.get("name"))
            .collect();
        return Ok(json!({"columns":names,"rows":body.get("dataset"),"count":body.get("count")}));
    }
    Ok(body)
}

async fn call(client: &Client, endpoint: &str, params: &Value) -> Result<Value, Error> {
    let argument = params.get("arguments").unwrap_or(&Value::Null);
    let (query, rows) = match params.get("name").and_then(Value::as_str) {
        Some("list_tables") => (
            "SELECT table_name, designatedTimestamp, partitionBy FROM tables() ORDER BY 1".into(),
            LIMIT,
        ),
        Some("describe_table") => {
            let table = argument
                .get("table")
                .and_then(Value::as_str)
                .filter(|name| {
                    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .ok_or("bad table name")?;
            (format!("SHOW COLUMNS FROM {table}"), LIMIT)
        }
        Some("query") => {
            let query = argument
                .get("sql")
                .and_then(Value::as_str)
                .filter(|query| !query.trim().is_empty())
                .ok_or("sql is empty")?;
            let rows = match argument.get("max_rows") {
                Some(value) => value
                    .as_i64()
                    .ok_or("max_rows must be a whole number")?
                    .clamp(1, LIMIT as i64) as u64,
                None => 200,
            };
            (query.to_owned(), rows)
        }
        _ => return Err("unknown tool".into()),
    };
    sql(client, endpoint, &query, rows).await
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let url = std::env::var("QUESTDB_URL").unwrap_or_else(|_| "http://127.0.0.1:9000".into());
    let endpoint = format!("{}/exec", url.trim_end_matches('/'));
    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(request) = serde_json::from_str::<Value>(&line?) else {
            continue;
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        let params = request.get("params").unwrap_or(&Value::Null);
        let result = match request.get("method").and_then(Value::as_str) {
            Some("initialize") => json!({
                "protocolVersion":params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2024-11-05"),
                "capabilities":{"tools":{}},"serverInfo":{"name":"questdb","version":"0.1.0"}
            }),
            Some("ping") => json!({}),
            Some("tools/list") => tools(),
            Some("tools/call") => match call(&client, &endpoint, params).await {
                Ok(value) => json!({"content":[{"type":"text","text":value.to_string()}]}),
                Err(error) => {
                    json!({"content":[{"type":"text","text":error.to_string()}],"isError":true})
                }
            },
            _ => {
                let error = json!({"jsonrpc":"2.0","id":id,
                    "error":{"code":-32601,"message":"unknown method"}});
                writeln!(stdout, "{error}")?;
                stdout.flush()?;
                continue;
            }
        };
        let reply = json!({"jsonrpc":"2.0","id":id,"result":result});
        writeln!(stdout, "{reply}")?;
        stdout.flush()?;
    }
    Ok(())
}
