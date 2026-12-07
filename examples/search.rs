use dicom_grep_core::{CancellationToken, SearchCriteria, SearchService, Tag};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args_os().skip(1);
    let directory = arguments
        .next()
        .ok_or("usage: search <directory> [patient-name-text]")?;
    let text = arguments
        .next()
        .unwrap_or_default()
        .into_string()
        .map_err(|_| "search text must be valid Unicode")?;
    let criteria = SearchCriteria {
        search_path: directory.into(),
        search_tag: Some(Tag(0x0010, 0x0010)),
        search_text: text,
        include_subfolders: true,
        ..Default::default()
    };
    let report = SearchService::default().search(&criteria, &CancellationToken::default())?;
    for result in &report.matches {
        println!(
            "{} | {}",
            result.full_filename.display(),
            result.patient_name
        );
        for item in &result.items {
            println!("  {} | {}", item.tag, item.value_string);
        }
    }
    for issue in &report.issues {
        eprintln!("{}: {}", issue.path.display(), issue.message);
    }
    println!(
        "{:?}: {} / {} files searched, {} matches, {} issues",
        report.reason,
        report.searched_file_count,
        report.total_file_count,
        report.matches.len(),
        report.issues.len()
    );
    Ok(())
}
